"""Run the browser checks on a private display with a disposable relay."""

import filecmp
import json
import os
import re
import secrets
import signal
import subprocess as sp
import time
from contextlib import contextmanager
from pathlib import Path
from xml.sax.saxutils import escape

import hyprland_test

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("MELLOW_BIN", ROOT / "target/release")).resolve()


def chromium_helper():
    """Return the one Chromium this browser runs, as mellow_host::chromium finds it."""
    if path := os.environ.get("MELLOW_CEF_OSR"):
        return Path(path).resolve(strict=True)
    path = BIN / "cef/mellowcef"
    if path.is_file():
        return path.resolve()
    raise SystemExit("Set MELLOW_CEF_OSR or run with scripts/desktop-lab.sh.")


def checked(*args):
    return sp.check_output(args, timeout=6)


def key(command, shift=False, value=None):
    args = ["wtype", "-s", "55", "-M", "ctrl"]
    if shift:
        args += ["-M", "shift"]
    args += ["-k", command]
    if shift:
        args += ["-m", "shift"]
    args += ["-m", "ctrl"]
    if value is not None:
        args += ["-s", "90", "-d", "6", value, "-s", "60", "-k", "Return"]
    checked(*args)


def continue_upgrade(home):
    # The disposable profiles have no personal rules to copy. Choose Continue
    # and check that the browser records the choice before testing the tabs.
    answer = home / "ublock-origin-note"
    assert not answer.exists()
    checked("wtype", "-k", "Right", "-s", "100", "-k", "Return")
    wait_for(answer.is_file, 10)


def default_engine(gecko, *, webkit=False):
    key("t", value="> default engine")
    steps = ["-k", "Down", "-s", "75"] * (3 if webkit else 2 if gecko else 1)
    checked("wtype", "-s", "100", *steps, "-k", "Return", "-s", "400")


def gecko_executable(launcher):
    # The artifact build execs firefox-bin. Local builds ship two identical
    # copies of the browser and run the one we launched.
    sibling = launcher.with_name("firefox-bin")
    if sibling.is_file() and not filecmp.cmp(launcher, sibling, shallow=False):
        return sibling
    return launcher


def site_owners(home):
    # Avoid walking live cookie stores. Gecko may delete one of its own
    # subdirectories between scandir calls on Python 3.11.
    return set(home.glob("sites/*.owner")) | set(home.glob("spaces/*/*/sites/*.owner"))


def renderer_children(browser, binary):
    result = set()
    for path in Path(f"/proc/{browser.pid}/task").glob("*/children"):
        try:
            children = path.read_text().split()
        except FileNotFoundError:
            continue
        for child in children:
            try:
                if Path(f"/proc/{child}/exe").resolve(strict=True) == binary:
                    result.add(int(child))
            except FileNotFoundError:
                # A finished sibling must not hide a later live child.
                continue
    return result


@contextmanager
def suspended(browser, binary, pid):
    # Only signal a direct child of this test window. A pidfd continues to
    # refer to this process even if we restart it while it is suspended.
    fd = os.pidfd_open(pid)
    try:
        if pid not in renderer_children(browser, binary):
            raise RuntimeError("The renderer is no longer a child of this test window.")
        signal.pidfd_send_signal(fd, signal.SIGSTOP)
        try:
            yield fd
        finally:
            try:
                signal.pidfd_send_signal(fd, signal.SIGCONT)
            except ProcessLookupError:
                pass
    finally:
        os.close(fd)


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


def test_directory_prefix(name):
    # hyprctl's control socket includes a full revision plus a nonce.
    # Keep Chromium below the Unix socket limit even under a per-job TMPDIR.
    return "h" if hyprland_test.requested() or os.getenv("MELLOW_CHECK_TMP") else name


def focus_window(pid):
    if hyprland_test.requested():
        hyprland_test.focus(pid)
    elif not sway(f"[pid={pid}] focus")[0]["success"]:
        raise RuntimeError("Could not focus a browser window.")


def close_window(pid):
    if hyprland_test.requested():
        hyprland_test.close(pid)
    elif not sway(f"[pid={pid}] kill")[0]["success"]:
        raise RuntimeError("Could not close the browser window.")


def has_pointer():
    if hyprland_test.requested():
        return hyprland_test.has_pointer()
    return any(s["capabilities"] & 1 for s in sway("-t", "get_seats"))


def arrange_row(app_id, count, width, height):
    if count > 2 and hyprland_test.requested():
        hyprland_test.arrange(windows(app_id), width, height)


def windows(app_id="app.mellownext.lab"):
    if hyprland_test.requested():
        return hyprland_test.windows(app_id)

    def visit(node):
        if node.get("app_id") == app_id:
            yield node
        for children in ("nodes", "floating_nodes"):
            for child in node.get(children, []):
                yield from visit(child)

    return list(visit(sway("-t", "get_tree")))


def _private_bus(directory, start, env):
    # A default session daemon can autostart the system's document portal
    # and leave a dangling FUSE mount behind when the test tears down.
    # Start only services the fixture explicitly requests.
    config = directory / "session.conf"
    config.write_text(f"""<busconfig>
      <type>session</type><auth>EXTERNAL</auth>
      <listen>{escape(env["DBUS_SESSION_BUS_ADDRESS"])}</listen>
      <policy context="default">
        <allow send_destination="*"/><allow receive_sender="*"/><allow own="*"/>
      </policy>
    </busconfig>""")
    daemon = start(
        "bus-log",
        "dbus-daemon",
        "--nofork",
        "--nopidfile",
        f"--config-file={config}",
        env=env,
    )
    wait_for(lambda: (directory / "bus").is_socket() or daemon.poll() is not None)
    assert daemon.poll() is None


def _private_keyring(directory, start):
    # The local-only app exercises its actual system keyring path. Never send
    # a request or a prompt to the user's desktop. Both services die with Sway.
    home = directory / "home"
    home.mkdir(mode=0o700)
    env = {
        key: os.environ[key]
        for key in (
            "XDG_RUNTIME_DIR",
            "XDG_DATA_HOME",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "DBUS_SESSION_BUS_ADDRESS",
        )
    }
    env.update(HOME=str(home), PATH="/usr/bin:/bin", LANG="C.UTF-8")
    _private_bus(directory, start, env)
    # Only the daemon sees the throwaway login input.
    daemon = start(
        "keyring-log",
        "gnome-keyring-daemon",
        "--unlock",
        "--foreground",
        "--components=secrets",
        f"--control-directory={home}",
        env=env,
        stdin=sp.PIPE,
    )
    with daemon.stdin as stream:
        stream.write(secrets.token_urlsafe(32).encode())

    def ready():
        if daemon.poll() is not None:
            raise RuntimeError("The isolated test keyring stopped.")
        return (
            sp.run(
                ["busctl", "--user", "status", "org.freedesktop.secrets"],
                env=env,
                check=False,
                stdout=sp.DEVNULL,
                stderr=sp.DEVNULL,
                timeout=3,
            ).returncode
            == 0
        )

    wait_for(ready)


def _start_sway(directory, width, height, start):
    config = directory / "sway.conf"
    config.write_text(
        f"output * mode {width}x{height}\ndefault_border none\n"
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


@contextmanager
def window_session(directory, *, keyring=False):
    if os.getenv("MELLOW_CHECK_TMP") and os.getenv("MELLOW_BIN"):
        # A longer path sends helper_parent() in host/pipe/temporary.rs to /tmp,
        # outside this job. The cleanup check needs to observe the real leases.
        socket = (directory / f"mellow-next-{os.geteuid()}" / "cef-XXXXXXXXXX"
                  / "org.chromium.Chromium.XXXXXX/SingletonSocket")
        if len(os.fsencode(socket)) >= 108:
            raise ValueError(f"Choose a shorter MELLOW_CHECK_TMP for the display in {directory}")
    previous = os.environ.copy()
    children = []

    def start(name, *args, env=None, stdin=sp.DEVNULL):
        with (directory / name).open("wb") as stream:
            child = sp.Popen(
                args, stdin=stdin, stdout=stream, stderr=sp.STDOUT, env=env
            )
        children.append(child)
        return child

    try:
        # Never connect a virtual keyboard or capture tool to a user session.
        for key in (
            "DISPLAY",
            "XAUTHORITY",
            "WAYLAND_DISPLAY",
            "WAYLAND_SOCKET",
            "SWAYSOCK",
            "HYPRLAND_INSTANCE_SIGNATURE",
            "I3SOCK",
        ):
            os.environ.pop(key, None)
        # A forced desktop exit cannot run Rust destructors. Keep all
        # disposable renderer profiles inside this test's private tree.
        os.environ.update(
            TMPDIR=str(directory),
            XDG_RUNTIME_DIR=str(directory),
            XDG_CONFIG_HOME=str(directory / "config"),
            XDG_DATA_HOME=str(directory / "data"),
            XDG_CACHE_HOME=str(directory / "cache"),
            DBUS_SESSION_BUS_ADDRESS="unix:path=" + str(directory / "bus"),
        )
        if keyring:
            _private_keyring(directory, start)
        yield start
    except BaseException:
        for path in (
            directory / "compositor",
            directory / "xserver",
            directory / "openbox",
            directory / "hyprland-log",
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


@contextmanager
def headless_display(directory, width, height=760, *, keyring=False):
    with window_session(directory, keyring=keyring) as start:
        os.environ.update(
            XDG_SESSION_TYPE="wayland",
            WLR_HEADLESS_OUTPUTS="1",
            XDG_CURRENT_DESKTOP="sway",
            WLR_BACKENDS="headless",
            WLR_RENDERER="pixman",
            WLR_LIBINPUT_NO_DEVICES="1",
        )
        if node := os.environ.get("MELLOW_TEST_RENDER_NODE"):
            if (
                not re.fullmatch(r"/dev/dri/renderD[0-9]+", node)
                or not Path(node).is_char_device()
            ):
                raise RuntimeError("Choose a DRM render node for the GPU test.")
            os.environ.update(WLR_RENDERER="gles2", WLR_RENDER_DRM_DEVICE=node)
        if hyprland_test.requested():
            if not keyring:
                _private_bus(directory, start, os.environ.copy())
            hyprland_test.launch(directory, width, height, start, wait_for)
        else:
            _start_sway(directory, width, height, start)
        yield start


@contextmanager
def private_display(directory, count, width, height=760, *, keyring=False, rtt_ms=None):
    with browser_display(
        directory, count, width, height, keyring=keyring, rtt_ms=rtt_ms
    ) as (start, db, _):
        yield start, db


def browser_relay(directory, start, count, rtt_ms, author, traffic, direct_tls):
    db = directory / "profiles"
    link = [] if rtt_ms is None else [str(rtt_ms)]
    if direct_tls:
        link.append("--direct-tls")
    if traffic:
        link.append("--traffic")
    relay = start(
        "relay",
        BIN / "mellow-lab",
        "resume-local" if author else "local",
        db,
        str(count),
        *link,
        stdin=sp.PIPE if author or traffic else sp.DEVNULL,
    )

    def ready():
        if relay.poll() is not None:
            raise RuntimeError("The test relay stopped during setup.")
        return (
            (db / f"peer-{count}.mellow.json").is_file()
            and (directory / "relay").stat().st_size
        )

    # A fresh TLS setup pairs test browsers in sequence before serving.
    wait_for(ready, seconds=90 + (rtt_ms or 0) * 0.15 if direct_tls else 10)
    return db, relay


@contextmanager
def browser_display(
    directory,
    count,
    width,
    height,
    *,
    keyring=False,
    rtt_ms=None,
    author=False,
    traffic=False,
    direct_tls=False,
):
    with headless_display(directory, count * width, height, keyring=keyring) as start:
        db, relay = browser_relay(directory, start, count, rtt_ms, author, traffic, direct_tls)
        start("keyboard", "wtype", "-k", "Escape", "-s", "3600000")
        time.sleep(0.2)
        yield start, db, relay
