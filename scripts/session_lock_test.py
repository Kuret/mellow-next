"""Run a test login manager on a throwaway D-Bus socket."""

import os
from contextlib import contextmanager
from threading import Event, Thread
from xml.sax.saxutils import escape

from gi.repository import Gio, GLib
from wayland_test import wait_for

NAME = "org.freedesktop.login1"
ROOT = "/org/freedesktop/login1"
SESSION = NAME + ".Session"
MANAGER = NAME + ".Manager"
SCHEMA = f"""
<node><interface name="{MANAGER}">
  <method name="GetSessionByPID">
    <arg type="u" direction="in"/>
    <arg type="o" direction="out"/>
  </method>
  <method name="GetSession">
    <arg type="s" direction="in"/>
    <arg type="o" direction="out"/>
  </method>
</interface></node>
"""


def private_login_bus(root, start):
    socket = root / "login-bus"
    assert not socket.exists() and not socket.is_symlink()
    address = f"unix:path={socket}"
    config = root / "login-bus.conf"
    config.write_text(f"""<busconfig>
      <type>system</type><auth>EXTERNAL</auth>
      <listen>{escape(address)}</listen>
      <policy context="default">
        <allow send_destination="*"/><allow receive_sender="*"/><allow own="*"/>
      </policy>
    </busconfig>""")
    daemon = start(
        "login-bus.log",
        "dbus-daemon",
        "--nofork",
        "--nopidfile",
        "--config-file=" + str(config),
    )
    wait_for(lambda: socket.is_socket() or daemon.poll() is not None)
    assert daemon.poll() is None
    return dict(os.environ, DBUS_SYSTEM_BUS_ADDRESS=address)


class Login:
    def __init__(self, bus, display):
        self.bus = bus
        self.display = display
        self.path = ROOT + ("/session/c5" if display else "/session/c2")
        self.resolved = Event()

    def find(self, _bus, _sender, _path, _interface, method, params, invocation):
        if method == "GetSessionByPID" and self.display:
            invocation.return_dbus_error(NAME + ".NoSessionForPID", "No session")
            return
        assert (method, params.unpack()) == (
            ("GetSession", ("auto",)) if self.display else ("GetSessionByPID", (0,))
        )
        self.resolved.set()
        invocation.return_value(GLib.Variant("(o)", (self.path,)))

    def lock(self, path=None):
        self.bus.emit_signal(None, path or self.path, SESSION, "Lock", None)

    def sleep(self, entering):
        self.bus.emit_signal(
            None, ROOT, MANAGER, "PrepareForSleep", GLib.Variant("(b)", (entering,))
        )

    def changed(self, key, value):
        values = {key: GLib.Variant("b", value)} if value is not None else {}
        invalid = [] if values else [key]
        self.bus.emit_signal(
            None,
            self.path,
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            GLib.Variant("(sa{sv}as)", (SESSION, values, invalid)),
        )


@contextmanager
def login(root, *, display=False):
    # The fixture never looks up an address from the host or attempts to
    # claim a well-known name on an existing login or desktop session.
    bus = Gio.DBusConnection.new_for_address_sync(
        f"unix:path={root}/login-bus",
        Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT
        | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION,
        None,
        None,
    )
    service = Login(bus, display)
    loop = GLib.MainLoop()
    worker = Thread(target=loop.run, daemon=True)
    descriptor = Gio.DBusNodeInfo.new_for_xml(SCHEMA)
    bus.register_object(ROOT, descriptor.interfaces[0], service.find, None, None)
    worker.start()
    try:
        result = bus.call_sync(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "RequestName",
            GLib.Variant("(su)", (NAME, 4)),
            GLib.VariantType.new("(u)"),
            Gio.DBusCallFlags.NONE,
            3000,
            None,
        )
        assert result.unpack() == (1,)
        yield service
    finally:
        bus.close_sync(None)
        loop.quit()
        worker.join(timeout=2)
