"""Answer for the operating system's color scheme on a private test bus only.

Write light, dark or none to the scheme file to change the setting. The bus
then carries the same signal as a desktop portal on a real session.
"""

import os
from pathlib import Path

from gi.repository import Gio, GLib

PORTAL = "org.freedesktop.portal.Desktop"
OBJECT = "/org/freedesktop/portal/desktop"
SPACE, KEY = "org.freedesktop.appearance", "color-scheme"
VALUES = {"none": 0, "dark": 1, "light": 2}
SCHEMA = """
<node><interface name="org.freedesktop.portal.Settings">
  <property name="version" type="u" access="read"/>
  <method name="Read">
    <arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/>
  </method>
  <method name="ReadOne">
    <arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/>
  </method>
  <signal name="SettingChanged"><arg type="s"/><arg type="s"/><arg type="v"/></signal>
</interface></node>
"""


def serve():
    root = Path(os.environ["XDG_RUNTIME_DIR"])
    address = f"unix:path={root}/bus"
    source = root / "scheme"
    if (
        not root.name.startswith("mellow-browser-")
        or os.environ.get("DBUS_SESSION_BUS_ADDRESS") != address
        or not source.is_file()
    ):
        raise RuntimeError("The settings fixture requires a private test display.")
    bus = Gio.DBusConnection.new_for_address_sync(
        address,
        Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT
        | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION,
        None,
        None,
    )
    current = source.read_text().strip()

    def answer(_bus, _sender, _object, _interface, method, parameters, invocation):
        if parameters.unpack() != (SPACE, KEY):
            invocation.return_dbus_error(
                "org.freedesktop.portal.Error.NotFound", "Unknown setting"
            )
            return
        value = GLib.Variant("u", VALUES[current])
        # Only the older method wraps its reply twice.
        if method == "Read":
            value = GLib.Variant("v", value)
        invocation.return_value(GLib.Variant("(v)", (value,)))

    def check():
        nonlocal current
        latest = source.read_text().strip()
        if latest in VALUES and latest != current:
            current = latest
            value = GLib.Variant("u", VALUES[current])
            bus.emit_signal(
                None,
                OBJECT,
                "org.freedesktop.portal.Settings",
                "SettingChanged",
                GLib.Variant("(ssv)", (SPACE, KEY, value)),
            )
        return True

    descriptor = Gio.DBusNodeInfo.new_for_xml(SCHEMA)
    bus.register_object(
        OBJECT, descriptor.interfaces[0], answer, lambda *_: GLib.Variant("u", 2), None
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
    GLib.timeout_add(25, check)
    (root / "settings-ready").touch()
    GLib.MainLoop().run()


if __name__ == "__main__":
    serve()
