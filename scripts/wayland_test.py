"""Run the browser checks on their own Sway display and disposable relay."""

import json
import os
import subprocess as sp
import time
from contextlib import contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("MELLOW_BIN", ROOT / "target/release")).resolve()


def checked(*args):
    return sp.check_output(args, timeout=6)


def wait_for(test, seconds=10):
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        result = test()
        if result:
            return result
        time.sleep(0.01)
    raise TimeoutError(f"Timed out waiting for {test.__name__}")


def sway(*args):
    return json.loads(checked("swaymsg", "-r", *args))


def windows(app_id="app.mellownext.lab"):
    def visit(node):
        if node.get("app_id") == app_id:
            yield node
        for child in node.get("nodes", []):
            yield from visit(child)

    return list(visit(sway("-t", "get_tree")))


@contextmanager
def private_display(directory, count, width, height=760):
    previous = os.environ.copy()
    children = []

    def start(name, *args, env=None):
        with (directory / name).open("wb") as stream:
            child = sp.Popen(
                args, stdin=sp.DEVNULL, stdout=stream, stderr=sp.STDOUT, env=env
            )
        children.append(child)
        return child

    try:
        # Never connect a virtual keyboard or capture tool to a user session.
        for key in (
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "WAYLAND_SOCKET",
            "SWAYSOCK",
            "HYPRLAND_INSTANCE_SIGNATURE",
            "I3SOCK",
        ):
            os.environ.pop(key, None)
        os.environ.update(
            XDG_RUNTIME_DIR=str(directory),
            XDG_CONFIG_HOME=str(directory / "config"),
            XDG_DATA_HOME=str(directory / "data"),
            XDG_CACHE_HOME=str(directory / "cache"),
            XDG_SESSION_TYPE="wayland",
            WLR_HEADLESS_OUTPUTS="1",
            XDG_CURRENT_DESKTOP="sway",
            WLR_BACKENDS="headless",
            WLR_RENDERER="pixman",
            WLR_LIBINPUT_NO_DEVICES="1",
            DBUS_SESSION_BUS_ADDRESS="unix:path=" + str(directory / "bus"),
        )
        config = directory / "sway.conf"
        config.write_text(
            f"output * mode {count * width}x{height}\ndefault_border none\n"
            "xwayland disable\nfocus_follows_mouse no\n"
        )
        start("compositor", "sway", "-c", config)
        ipc = wait_for(lambda: next(directory.glob("sway-ipc*.sock"), None))
        wayland = wait_for(
            lambda: next(
                (p for p in directory.glob("wayland-*") if p.is_socket()), None
            )
        )
        os.environ.update(SWAYSOCK=str(ipc), WAYLAND_DISPLAY=wayland.name)
        if [o["name"] for o in sway("-t", "get_outputs")] != ["HEADLESS-1"]:
            raise RuntimeError("The test display must have one headless output.")
        db = directory / "profiles"
        start("relay", BIN / "mellow-lab", "local", db, str(count))
        wait_for(
            lambda: (
                (db / f"peer-{count}.mellow.json").is_file()
                and (directory / "relay").stat().st_size
            )
        )
        start("keyboard", "wtype", "-k", "Escape", "-s", "3600000")
        time.sleep(0.2)
        yield start, db
    except BaseException:
        for path in (
            directory / "compositor",
            directory / "peer-1",
            directory / "peer-restored",
            directory / "relay",
        ):
            if path.is_file():
                print(path.name, path.read_text(errors="replace")[-800:])
        raise
    finally:
        for child in reversed(children):
            if child.poll() is None:
                child.terminate()
            try:
                child.wait(timeout=3)
            except sp.TimeoutExpired:
                child.kill()
                child.wait()
        os.environ.clear()
        os.environ.update(previous)
