"""Query the browser's real AT-SPI tree on an isolated test bus."""

import os
import shutil
import subprocess as sp
from pathlib import Path
from xml.sax.saxutils import escape

from wayland_test import wait_for

ACCESSIBLE = "org.a11y.atspi.Accessible"
BUS = "org.a11y.Bus"
PROPERTIES = "org.freedesktop.DBus.Properties"
REGISTRY = ("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root")


def binary(name):
    for directory in ("/usr/lib", "/usr/libexec", "/usr/lib/at-spi2-core"):
        path = shutil.which(name, path=directory)
        if path:
            return path
    raise FileNotFoundError(name)


class ScreenReader:
    def __init__(self, start, root):
        # Never inspect the login session. The daemons, their sockets and
        # the accessibility data all stay in this temporary directory.
        assert os.environ["DBUS_SESSION_BUS_ADDRESS"] == f"unix:path={root}/bus"
        assert Path(os.environ["XDG_RUNTIME_DIR"]) == root
        os.environ.pop("AT_SPI_BUS_ADDRESS", None)
        os.environ["NO_AT_BRIDGE"] = "0"
        env = {
            k: os.environ[k]
            for k in (
                "XDG_RUNTIME_DIR",
                "XDG_CONFIG_HOME",
                "XDG_DATA_HOME",
                "XDG_CACHE_HOME",
                "DBUS_SESSION_BUS_ADDRESS",
            )
        }
        env.update(
            HOME=str(root),
            PATH="/usr/bin:/bin",
            LANG="C.UTF-8",
            GSETTINGS_BACKEND="memory",
        )
        config = root / "reader.conf"
        config.write_text(f"""<busconfig>
          <type>session</type><auth>EXTERNAL</auth>
          <listen>{escape(env["DBUS_SESSION_BUS_ADDRESS"])}</listen>
          <policy context="default"><allow send_destination="*"/><allow receive_sender="*"/><allow own="*"/></policy>
        </busconfig>""")
        start(
            "bus-log",
            "dbus-daemon",
            "--nofork",
            "--nopidfile",
            f"--config-file={config}",
            env=env,
        )
        wait_for(lambda: (root / "bus").is_socket())
        start(
            "reader-log", binary("at-spi-bus-launcher"), "--launch-immediately", env=env
        )
        query = [
            "gdbus",
            "call",
            "--session",
            "--dest",
            BUS,
            "--object-path",
            "/org/a11y/bus",
            "--method",
        ]

        def ready():
            return (
                sp.run(
                    [*query, BUS + ".GetAddress"],
                    env=env,
                    check=False,
                    capture_output=True,
                    timeout=2,
                ).returncode
                == 0
            )

        wait_for(ready)
        # Start the registry directly, without activating a login service.
        start("registry-log", binary("at-spi2-registryd"), env=env)

        import gi

        gi.require_version("Atspi", "2.0")
        from gi.repository import Atspi, Gio, GLib

        self.GL = GLib
        self.focused = int(Atspi.StateType.FOCUSED)
        self.checked = int(Atspi.StateType.CHECKED)
        self.selected = int(Atspi.StateType.SELECTED)
        self.showing = int(Atspi.StateType.SHOWING)
        self.roles = Atspi.Role
        flags = (
            Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT
            | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION
        )
        session = Gio.DBusConnection.new_for_address_sync(
            env["DBUS_SESSION_BUS_ADDRESS"], flags, None, None
        )
        launcher = BUS, "/org/a11y/bus"
        (address,) = self.call(session, launcher, BUS, "GetAddress")
        assert address.startswith("unix:path=" + str(root) + "/")
        self.bus = Gio.DBusConnection.new_for_address_sync(address, flags, None, None)
        wait_for(
            lambda: self.call(
                self.bus,
                ("org.freedesktop.DBus", "/org/freedesktop/DBus"),
                "org.freedesktop.DBus",
                "NameHasOwner",
                GLib.Variant("(s)", (REGISTRY[0],)),
            )[0]
        )
        self.call(
            session,
            launcher,
            PROPERTIES,
            "Set",
            GLib.Variant(
                "(ssv)", ("org.a11y.Status", "IsEnabled", GLib.Variant("b", True))
            ),
        )
        session.close_sync(None)

    @staticmethod
    def call(bus, obj, api, method, args=None):
        return bus.call_sync(*obj, api, method, args, None, 1, 1500, None).unpack()

    def tree(self):
        def get(obj, name):
            return self.call(self.bus, obj, ACCESSIBLE, name)[0]

        pending = list(get(REGISTRY, "GetChildren"))
        controls = {}
        result = []
        while pending:
            elem = pending.pop()
            (name,) = self.call(
                self.bus,
                elem,
                PROPERTIES,
                "Get",
                self.GL.Variant("(ss)", (ACCESSIBLE, "Name")),
            )
            role = self.roles(get(elem, "GetRole"))
            states = get(elem, "GetState")
            controls[name] = elem
            result.append((name, role, states[0]))
            pending.extend(reversed(get(elem, "GetChildren")))
            assert len(result) <= 1500
        self.controls = controls
        return result

    def wait(self, check, seconds=12):
        # Return the tree that passed, so a caller can inspect that moment.
        last = []

        def test():
            nonlocal last
            try:
                # A page may navigate between individual D-Bus requests.
                last = self.tree()
            except self.GL.Error:
                return False
            return check(last)

        try:
            wait_for(test, seconds=seconds)
        except TimeoutError as error:
            raise TimeoutError([(n, r.value_nick) for n, r, _ in last][:48]) from error
        return last

    def control(self, name, role, state=None):
        self.wait(
            lambda nodes: any(
                n == name and r == role and (state is None or bits & (1 << state))
                for n, r, bits in nodes
            )
        )

    def grab_focus(self, name):
        assert self.call(
            self.bus, self.controls[name], "org.a11y.atspi.Component", "GrabFocus"
        ) == (True,)

    def invoke(self, name):
        assert self.call(
            self.bus,
            self.controls[name],
            "org.a11y.atspi.Action",
            "DoAction",
            self.GL.Variant("(i)", (0,)),
        ) == (True,)

    def read(self, focus, checked=True):
        role = self.roles

        def ready(nodes):
            assert not any("DoNotReadThis" in name for name, _, _ in nodes)
            if sum(r == role.DOCUMENT_WEB for _, r, _ in nodes) != 1:
                return False
            by_name = {name: (r, states) for name, r, states in nodes}
            required = {
                "Azores": role.HEADING,
                "West of Pico": role.LABEL,
                "Another island": role.LINK,
                "Public": role.CHECK_BOX,
                "Name": role.ENTRY,
                "Passphrase": role.PASSWORD_TEXT,
            }
            if any(
                name not in by_name or by_name[name][0] != r
                for name, r in required.items()
            ):
                return False
            if bool(by_name["Public"][1] & (1 << self.checked)) != checked:
                return False
            return focus in by_name and by_name[focus][1] & (1 << self.focused)

        self.wait(ready)

    def covered(self):
        def clear(nodes):
            return sum(r == self.roles.APPLICATION for _, r, _ in nodes) == 2 and all(
                r != self.roles.DOCUMENT_WEB
                and name not in ("Azores", "West of Pico", "Saved locally")
                for name, r, _ in nodes
            )

        self.wait(clear)
