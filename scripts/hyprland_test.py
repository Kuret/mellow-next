"""Run Hyprland 0.57 on a private KWin virtual output with no physical seats."""

import json
import os
import subprocess as sp


def requested():
    return os.environ.get("MELLOW_TEST_HYPRLAND") == "1"


def _ctl(*args):
    return sp.check_output(("hyprctl", *args), timeout=6, text=True).strip()


def _info(name):
    return json.loads(_ctl("-j", name))


def _dispatch(pid, command, options=""):
    selector = f'window="pid:{int(pid)}"'
    if options:
        selector += "," + options
    result = _ctl("dispatch", f"hl.dsp.{command}({{{selector}}})")
    if result != "ok":
        raise RuntimeError(f"Hyprland refused {command} on PID {pid}.", result)


def focus(pid):
    _dispatch(pid, "focus")


def close(pid):
    _dispatch(pid, "window.close")


def has_pointer():
    return bool(_info("devices")["mice"])


def windows(app_id):
    focused = _info("activewindow").get("address")
    return [
        {
            "id": item["address"],
            "pid": item["pid"],
            "name": item["title"],
            "focused": item["address"] == focused,
            "fullscreen_mode": item["fullscreen"],
            "rect": {
                "x": item["at"][0],
                "y": item["at"][1],
                "width": item["size"][0],
                "height": item["size"][1],
            },
        }
        for item in _info("clients")
        if item["mapped"] and item["class"] == app_id
    ]


def arrange(peers, width, height):
    # Dwindle splits a tile recursively after the second window. The
    # timing test samples all five sidebars in one horizontal screenshot.
    for index, item in enumerate(peers):
        pid = item["pid"]
        _dispatch(pid, "window.float", 'action="set"')
        _dispatch(pid, "window.resize", f"x={width},y={height}")
        _dispatch(pid, "window.move", f"x={index * width},y=0")


def launch(directory, width, height, start, wait_for):
    # No user compositor or session bus can be inherited. The launcher
    # also hides the host home, runtime directory and input devices.
    parent = directory / "parent"
    kwin = start(
        "compositor",
        "kwin_wayland",
        "--virtual",
        # All input goes to the nested compositor. The outer, disposable
        # display otherwise goes idle after five minutes during long runs.
        "--no-lockscreen",
        "--width",
        str(width),
        "--height",
        str(height),
        "--socket",
        parent.name,
    )

    def parent_started():
        if kwin.poll() is not None:
            raise RuntimeError("The virtual output stopped before Hyprland started.")
        return parent.is_socket()

    wait_for(parent_started)
    os.environ.update(
        WAYLAND_DISPLAY=parent.name,
        HYPRLAND_NO_SD_NOTIFY="1",
        HYPRLAND_NO_SD_VARS="1",
        HYPRLAND_NO_RT="1",
        XDG_CURRENT_DESKTOP="Hyprland",
    )
    config = directory / "hyprland.lua"
    config.write_text(
        f'hl.monitor({{ output="", mode="{width}x{height}@60", position="0x0", scale=1 }})\n'
        """hl.config({
    general = { gaps_in=0, gaps_out=0, border_size=0, layout="dwindle" },
    decoration = { rounding=0, shadow={enabled=false}, blur={enabled=false} },
    animations = { enabled=false },
    input = { kb_layout="us", follow_mouse=0 },
    misc = { disable_hyprland_logo=true, disable_splash_rendering=true },
    xwayland = { enabled=false },
})
"""
    )
    proc = start("hyprland-log", "Hyprland", "-c", config)

    def private_socket(pattern):
        if proc.poll() is not None:
            raise RuntimeError("Hyprland stopped before its display was ready.")
        return next((p for p in directory.glob(pattern) if p.is_socket()), None)

    ctl = wait_for(lambda: private_socket("hypr/*/.socket.sock"))
    session = wait_for(lambda: private_socket("wayland-*"))
    os.environ.update(
        HYPRLAND_INSTANCE_SIGNATURE=ctl.parent.name,
        WAYLAND_DISPLAY=session.name,
    )
    if errors := _ctl("configerrors"):
        raise RuntimeError("Hyprland rejected its temporary configuration.", errors)
    monitors = wait_for(lambda: _info("monitors"))
    if [(m["name"], m["width"], m["height"], m["scale"]) for m in monitors] != [
        ("WAYLAND-1", width, height, 1)
    ]:
        raise RuntimeError("Unexpected Hyprland output size or scale.")
