"""Respond to the desktop file chooser on a private test bus only.

Tests use a separate listener and two fixed samples. They can suspend or
cancel a response without reaching a native file picker in the login session.
"""

import os
from pathlib import Path

from gi.repository import Gio, GLib

PORTAL = "org.freedesktop.portal.Desktop"
OBJECT = "/org/freedesktop/portal/desktop"
SCHEMA = """
<node><interface name="org.freedesktop.portal.FileChooser">
  <property name="version" type="u" access="read"/>
  <method name="OpenFile">
    <arg type="s" direction="in"/>
    <arg type="s" direction="in"/>
    <arg type="a{sv}" direction="in"/>
    <arg type="o" direction="out"/>
  </method>
</interface></node>
"""


def serve():
    root = Path(os.environ["XDG_RUNTIME_DIR"])
    address = f"unix:path={root}/bus"
    if (
        not root.name.startswith("mellow-browser-")
        or os.environ.get("DBUS_SESSION_BUS_ADDRESS") != address
        or not (root / "stand-in").is_file()
    ):
        raise RuntimeError("The file chooser fixture requires a private test display.")
    bus = Gio.DBusConnection.new_for_address_sync(
        address,
        Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT
        | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION,
        None,
        None,
    )
    call = bus.call_sync(
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "RequestName",
        GLib.Variant("(su)", (PORTAL, 4)),
        GLib.VariantType.new("(u)"),
        Gio.DBusCallFlags.NONE,
        3000,
        None,
    )
    if call.unpack() != (1,):
        raise RuntimeError("The test bus must start empty.")
    sequence = 0

    def choose(_bus, sender, _object, _interface, method, parameters, invocation):
        nonlocal sequence
        assert method == "OpenFile"
        _, _, options = parameters.unpack()
        assert options.get("modal") and not options.get("directory")
        adding = options.get("accept_label") == "Add open tabs"
        if adding:
            assert not options.get("multiple")
        else:
            assert options.get("accept_label") == "Review"
        sequence += 1
        seq = sequence
        handle = options["handle_token"]
        label = sender[1:].replace(".", "_")
        path = f"{OBJECT}/request/{label}/{handle}"
        multiple = options.get("multiple")
        (root / f"asked-{seq}").write_text("many" if multiple else "one")
        invocation.return_value(GLib.Variant("(o)", (path,)))

        def finish():
            if not (root / f"send-{seq}").exists():
                return True
            sample = "Open tabs.json" if adding else "Trail notes.txt"
            files = [root / "Samples" / sample]
            if multiple:
                files.append(root / "Samples" / "Ridge.csv")
            cancel = (root / f"cancel-{seq}").exists()
            body = (
                {}
                if cancel
                else {"uris": GLib.Variant("as", [file.as_uri() for file in files])}
            )
            bus.emit_signal(
                sender,
                path,
                "org.freedesktop.portal.Request",
                "Response",
                GLib.Variant("(ua{sv})", (1 if cancel else 0, body)),
            )
            (root / f"answered-{seq}").touch()
            return False

        GLib.timeout_add(45, finish)

    descriptor = Gio.DBusNodeInfo.new_for_xml(SCHEMA)
    bus.register_object(
        OBJECT, descriptor.interfaces[0], choose, lambda *_: GLib.Variant("u", 4), None
    )
    (root / "portal-ready").touch()
    GLib.MainLoop().run()


if __name__ == "__main__":
    serve()
