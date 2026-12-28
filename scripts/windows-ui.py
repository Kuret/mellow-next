#!/usr/bin/env python3
"""Exercise the GPUI window from a local Windows build in a private Wine prefix."""

import argparse
import os
import runpy
import secrets
import shutil
import subprocess as sp
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path
from zipfile import ZipFile

from PIL import ImageGrab
from typing_test import PRACTICE
from wayland_test import ROOT, checked, headless_display, wait_for
from webgl_test import PAGE, matches, site

SOFTWARE = b"""<!doctype html>
<title>Software fallback</title>
<style>body{background:#4033bf}
div{position:fixed;width:95px;height:95px}
#blue{top:0;left:0;background:#3050db}
#pink{bottom:0;right:0;background:#e5306e}</style>
<div id=blue></div><div id=pink></div>"""


APP = r"C:\Mellow\mellow-desktop.exe"
DATA = "C:\\" + "browser-profile-" * 8

WHEEL = b"""<!doctype html>
<title>Cliff trail</title>
<style>body{margin:0;height:400vh}
aside{position:fixed;right:0;top:0;width:25vw;height:100vh;overflow:auto;background:#375b80}
div{height:400vh}</style>
<aside id=tree><div></div></aside>
<script>
const start = navigator.userAgent.includes("Gecko/") ? '#9536cf' : '#3050db';
document.body.style.background = start;
onscroll = () => document.body.style.background = scrollY > 1 ? '#3d825c' : start;
tree.onscroll = () => tree.style.background = tree.scrollTop > 1 ? '#e5306e' : '#375b80';
</script>"""

DRAFT = b"""<!doctype html>
<title>Lake journal</title>
<body style="background:#375b80"><textarea id=note autofocus></textarea>
<script>
document.cookie = 'mellow=ordinary; path=/';
note.oninput = () => document.body.style.background =
    note.value === 'Marble Ridge' && document.cookie.includes('mellow=ordinary') ? '#3d825c' : '#375b80';
</script>"""

INCOMING = b"""<!doctype html>
<title>Trail map</title>
<body style="background:#99312a"><script>
if (!document.cookie.includes('mellow=ordinary'))
    document.body.style.background = '#eeaf36';
</script>"""


def start_x(root, start, gpu, width, height):
    # Both the X server and the outer Wayland display belong to this run.
    auth = root / "auth"
    auth.touch(0o600)
    cookie = secrets.token_hex(16)

    def authorize(display):
        sp.run(
            ["xauth", "-f", auth, "source", "-"],
            input=f"add {display} . {cookie}\n".encode(),
            check=True,
            timeout=3,
        )

    authorize(":0")
    geometry = f"{width}x{height}"
    server = (
        ["Xwayland", "-fullscreen", "-output", "HEADLESS-1", "-geometry", geometry]
        if gpu
        else ["Xvfb", "-screen", "0", f"{geometry}x24"]
    )
    x = start(
        "xserver",
        *server,
        "-nolisten",
        "tcp",
        "-noreset",
        "-auth",
        auth,
        "-displayfd",
        "1",
    )

    def ready():
        if x.poll() is not None:
            raise RuntimeError("The private X server stopped.")
        for line in (root / "xserver").read_bytes().splitlines():
            if line.isdigit():
                return ":" + line.decode("ascii")

    display = wait_for(ready)
    authorize(display)
    os.environ.update(DISPLAY=display, XAUTHORITY=str(auth), HOME=str(root / "home"))
    start("openbox", "openbox", "--sm-disable")
    wait_for(lambda: b"0x" in checked("xprop", "-root", "_NET_SUPPORTING_WM_CHECK"))


@contextmanager
def prepare(files, archive, root, scale, system_wine=False, compositor=False):
    prefix = root / "wine"
    env = {
        "HOME": str(root / "home"),
        "TMPDIR": str(root),
        "WINEPREFIX": str(prefix),
        "LANG": "C.UTF-8",
        "PATH": (str(files / "bin") + ":" if files and not system_wine else "")
        + os.environ["PATH"],
        "WINEDEBUG": "-all",
        "WINEDLLOVERRIDES": "mscoree,mshtml=",
        "DXVK_LOG_LEVEL": "error",
        "DXVK_LOG_PATH": str(root),
        "XDG_RUNTIME_DIR": str(root),
        "XDG_CACHE_HOME": str(root / "cache"),
        "DISPLAY": os.environ["DISPLAY"],
        "XAUTHORITY": os.environ["XAUTHORITY"],
    }
    if "VK_DRIVER_FILES" in os.environ:
        env["VK_DRIVER_FILES"] = os.environ["VK_DRIVER_FILES"]
    if not files:
        env["LIBGL_ALWAYS_SOFTWARE"] = "1"

    def run(*cmd):
        sp.run(cmd, check=True, env=env, timeout=90, cwd=root, stdout=sp.DEVNULL)

    try:
        run("wine", "wineboot", "--init")
        run("wineserver", "-w")
        folder = prefix / "drive_c/Mellow"
        runpy.run_path(ROOT / "scripts/windows-smoke.py")["extract"](
            archive, folder, compositor
        )
        if compositor:
            env["MELLOW_GECKO_COMPOSITOR"] = "1"
        with ZipFile(archive) as source:
            # Only ordinary local builds. Never join a configured trial.
            source.extract("mellow-desktop.exe", folder)
        if files:
            system = prefix / "drive_c/windows/system32"
            if system.resolve() != system.absolute():
                raise RuntimeError(
                    "The test prefix has an unexpected system directory."
                )
            for subdir, pattern in [
                ("icu", "icu*68.dll"),
                ("dxvk", "d3d11.dll"),
                ("dxvk", "dxgi.dll"),
            ]:
                if system_wine and subdir == "icu":
                    continue
                binaries = files / "lib/wine" / subdir / "x86_64-windows"
                if subdir == "dxvk" and not (binaries / pattern).is_file():
                    raise RuntimeError(f"Cannot find {binaries / pattern}.")
                for library in binaries.glob(pattern):
                    destination = system / library.name
                    # A prefix can contain symlinks to the Wine installation.
                    destination.unlink(missing_ok=True)
                    shutil.copyfile(library, destination)
            for dll in ["d3d11", "dxgi"]:
                run(
                    "wine",
                    "reg",
                    "add",
                    r"HKCU\Software\Wine\DllOverrides",
                    "/v",
                    dll,
                    "/d",
                    "native",
                    "/f",
                )
        if scale != 1:
            run(
                "wine",
                "reg",
                "add",
                r"HKCC\Software\Fonts",
                "/v",
                "LogPixels",
                "/t",
                "REG_DWORD",
                "/d",
                str(int(scale * 96)),
                "/f",
            )
            run("wineserver", "-w")
        env.update(
            MELLOW_ACCELERATED="" if system_wine else "shared",
            MELLOW_GRAPHICS_TRACE="1",
            GPUI_DISABLE_DIRECT_COMPOSITION="1",
        )
        yield env
    finally:
        if prefix.is_dir():
            sp.run(["wineserver", "-k"], check=False, env=env, timeout=10)
            run("wineserver", "-w")


def gecko_version(root, env):
    # Report the first launch separately. Proton can stop here before
    # Firefox reaches its main function in a newly created Wine prefix.
    result = sp.run(
        [
            "wine",
            r"C:\Mellow\gecko\firefox.exe",
            "--no-remote",
            "--headless",
            "--profile",
            r"C:\Mellow\version",
            "--version",
        ],
        cwd=root / "wine/drive_c/Mellow",
        env={**env, "MOZ_CRASHREPORTER_DISABLE": "1"},
        timeout=20,
        check=False,
    )
    if result.returncode:
        print(
            f"First Gecko version check failed (exit {result.returncode}). "
            "Testing texture transfers on subsequent launches only.",
            flush=True,
        )


def check_gecko_frames(root, env, executable):
    folder = root / "wine/drive_c/Mellow"
    shutil.copyfile(executable, folder / "test.exe")
    sp.run(
        [
            "wine",
            r"C:\Mellow\test.exe",
            "graphics::gecko_animation",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ],
        cwd=folder,
        env={**env, "MELLOW_GECKO": r"C:\Mellow\gecko\firefox.exe"},
        check=True,
        timeout=120,
    )


def check_registration(root, env, key):
    # All registry queries and the tested app must share this one-use prefix.
    if env.get("WINEPREFIX") != str(root / "wine") or root.is_symlink():
        raise RuntimeError("The test lost its private prefix.")

    def query(path, *args):
        result = sp.run(
            ["wine", "reg", "query", "HKCU\\Software\\" + path, *args],
            env=env,
            cwd=root,
            capture_output=True,
            check=False,
            timeout=6,
        )
        return result.stdout if result.returncode == 0 else None

    def review():
        key("ctrl+t")
        checked("xdotool", "type", "--delay", "30", ">windows web links")
        key("Return")

    def defaults():
        return [
            query(
                r"Microsoft\Windows\Shell\Associations\UrlAssociations"
                + "\\"
                + scheme
                + "\\UserChoice"
            )
            for scheme in ("http", "https")
        ]

    clients = r"Clients\StartMenuInternet\Mellow Next"
    handler = r"Classes\MellowNext.Preview"
    command = handler + r"\shell\open\command"
    previous = defaults()
    assert query(clients) is None and query(handler) is None
    review()
    assert query(handler) is None
    key("Down")
    key("Return")
    assert b"Mellow Next" in (
        query("RegisteredApplications", "/v", "Mellow Next") or b""
    )
    assert rb'"C:\Mellow\mellow-desktop.exe" --preview "%1"' in query(command, "/ve")
    for scheme in ["http", "https"]:
        assert b"MellowNext.Preview" in query(
            clients + r"\Capabilities\URLAssociations", "/v", scheme
        )
    assert previous == defaults()
    key("Escape")
    review()
    key("Down")
    key("Return")
    assert query(handler) is not None
    key("End")
    key("Return")
    assert query(clients) is None and query(handler) is None
    assert query("RegisteredApplications", "/v", "Mellow Next") is None
    assert previous == defaults()
    print(
        "Added and removed the HTTP and HTTPS listing without changing Windows defaults."
    )


def check_linked(key, left, top, width, height, scale, wait_page, read_title):
    checks = runpy.run_path(ROOT / "scripts/browser-smoke.py")
    w = (width / scale - 232 - 7 - 6) // 2
    h = height / scale - 14 - 26  # outer insets and the engine caption

    def move(x, y):
        checked(
            "xdotool",
            "mousemove",
            str(round(left + scale * x)),
            str(round(top + scale * y)),
        )
        time.sleep(0.08)

    def point(pane, x, y):
        move(232 + pane * (w + 6) + x * w, 7 + y * h)

    def separate():
        # Font metrics change the height of the warning. Locate the
        # highlighted 34 px "Use separately" row underneath it. Sample
        # inside the sidebar, away from both the labels and window border.
        image = ImageGrab.grab(xdisplay=os.environ["DISPLAY"])
        start = 265
        shades = [
            image.getpixel((round(left + 196 * scale), round(top + y * scale)))[0]
            for y in range(start, 402)
        ]
        background = sorted(shades)[len(shades) // 3]
        run = 0
        for y, shade in enumerate(shades, start):
            run = run + 1 if shade - background >= 15 else 0
            if run == 28:
                return y - 11

    def click():
        checked("xdotool", "click", "1")
        time.sleep(0.12)

    def choose(n):
        for _ in range(n):
            key("Down")
        key("Return")

    with checks["site"]() as (base, visits, _):

        def both(label):
            wait_for(lambda: all(visits[f"/observe/{i}/{label}"] for i in [0, 1]), 12)

        key("ctrl+t")
        checked("xdotool", "type", "--delay", "18", base + "/compare")
        key("Return")
        wait_page()
        time.sleep(0.5)
        title = read_title()
        try:
            key("ctrl+e")
            choose(5)
            assert visits["/compare"] == 1
            choose(1)
            wait_for(lambda: read_title().startswith(b"Compare engines"), 12)
            wait_for(lambda: visits["/compare"] == 3, 25)
            wait_page()
            time.sleep(0.75)
            point(0, 0.19, 0.15)
            both("hover")
            click()
            both("click")
            move(232 + 6 + 1.5 * w, 7 + h + 13)
            click()
            point(1, 0.17, 0.36)
            checked("xdotool", "mousedown", "1")
            point(1, 0.65, 0.36)
            checked("xdotool", "mouseup", "1")
            both("drag")
            point(1, 0.46, 0.66)
            checked("xdotool", "click", "--repeat", "3", "--delay", "100", "5")
            both("scroll")
            down = checks["check_nested_scroll"](visits)
            checked("xdotool", "click", "4")
            assert checks["check_nested_scroll"](visits) < down
            for i in [0, 1]:
                for label in ["click", "drag"]:
                    assert visits[f"/observe/{i}/{label}"] == 1
            # The button says Remove on the left and Keep on the right.
            point(1, 0.52, 0.9)
            click()
            time.sleep(0.36)
            click()
            time.sleep(0.15)
            assert not any("wrong" in path for path in visits)
            move(95, wait_for(separate))
            click()
            point(1, 0.52, 0.9)
            click()
            wait_for(lambda: visits["/observe/1/wrong"] == 1)
            point(1, 0.23, 0.9)
            click()
            checked("xdotool", "type", "--delay", "25", "x")
            wait_for(lambda: visits["/observe/1/typed"] == 1)
            time.sleep(0.3)
            assert not visits["/observe/0/typed"] and not visits["/observe/0/wrong"]
            key("Escape")
            choose(1)
            wait_for(lambda: read_title() == title)
            print(
                "Compared both Windows engines through a hover, click, drag, scroll, mismatch and independent input."
            )
        except Exception:
            print("Window size", width, height, "title", read_title(), "events", visits)
            raise


def check_site_data(engine, key, title, pixel, restart, owners):
    # Reuse the same Field checks page as the private Wayland tests.
    checks = runpy.run_path(ROOT / "scripts/browser-smoke.py")

    def enter(value):
        checked("xdotool", "type", "--delay", "19", value)
        key("Return")

    def new(value):
        key("ctrl+t")
        enter(value)

    def shown(expected):
        wait_for(lambda: matches(pixel(), expected), 25)

    def orchard():
        wait_for(lambda: "Orchard" in title())

    def back():
        key("ctrl+shift+l")
        wait_for(lambda: "Loose stone" in title())
        shown(green)

    initial, green, purple = (
        tuple(bytes.fromhex(checks[color]))
        for color in ("GECKO" if engine == "Gecko" else "BLUE", "GREEN", "PLUM")
    )
    with checks["site"]() as (base, visits, requests):

        def remember():
            new(base + "/field-check?save")
            shown(initial)
            new(base + "/field-check")
            shown(green)

        try:
            if engine == "Gecko":
                new("> default engine")
                key("Down")
                key("Down")
                key("Return")
            remember()
            key("ctrl+shift+n")
            enter("Camera club")
            wait_for(lambda: title() == "Mellow Next")
            new(base + "/field-check")
            shown(green)
            assert requests["cookie"] == 2
            assert checks["marker_counts"](requests) == [2]
            print(f"{engine} kept the same sign-in across two ordinary Spaces.")
            new("> new isolated")
            enter("Orchard")
            orchard()
            remember()
            assert requests["cookie"] == 3
            back()
            new("> new isolated")
            enter("River")
            wait_for(lambda: "River" in title())
            new(base + "/field-check")
            shown(purple)
            assert requests["cookie"] == 3
            back()
            new("> orchard")
            orchard()
            key("ctrl+2")
            shown(green)
            assert requests["cookie"] == 4
            assert checks["marker_counts"](requests) == [2, 2]
            back()
            before = visits.copy()
            restart()
            assert visits == before
            key("ctrl+1")
            shown(green)
            new("> orchard")
            orchard()
            key("ctrl+2")
            shown(green)
            print(f"{engine} reopened the isolated sign-in after lock and restart.")
            assert requests["cookie"] == 6
            assert checks["marker_counts"](requests) == [3, 3]
            before_clear = owners()
            assert len(before_clear) == 3
            new("> site data")
            key("Down")
            key("Return")
            key("Down")
            key("Return")

            def rotated():
                now = owners()
                return len(now) == 3 and len(now & before_clear) == 2

            wait_for(rotated, 15)
            time.sleep(0.25)
            key("ctrl+2")
            shown(purple)
            assert requests["cookie"] == 6
            new(base + "/field-check?save")
            shown(initial)
            key("ctrl+2")
            key("ctrl+r")
            shown(green)
            assert requests["cookie"] == 7
            new("> site data")
            key("Return")
            key("Down")
            key("Return")
            wait_for(lambda: len(owners()) == 2, 15)
            time.sleep(0.25)
            key("ctrl+2")
            shown(purple)
            back()
            key("ctrl+r")
            wait_for(lambda: requests["cookie"] == 8)
            shown(green)
            assert checks["marker_counts"](requests) == [1, 3, 4]
            print("Clearing the isolated Space left both ordinary Spaces signed in.")
        except Exception:
            print("Site data check failed", visits, requests, owners())
            raise


def browser_process(start, env, profile, name):
    # Under Wine the Unix launcher can die after Win32 has already
    # reported the app's exit. A batch file waits on the actual window
    # process. Only fixed test arguments, never a URL, go through cmd.
    directory = Path(env["WINEPREFIX"]) / "drive_c/Mellow"
    marker = directory / "result.txt"
    marker.unlink(missing_ok=True)
    (directory / "check.cmd").write_text(
        "@echo off\n"
        "set ERRORLEVEL=\n"
        f'"{APP}" %*\n'
        "set rc=%ERRORLEVEL%\n"
        ">C:\\Mellow\\result.txt echo %rc%\n"
        'if not "%rc%"=="0" exit /b 1\n'
        "exit /b 0\n",
        encoding="ascii",
        newline="\r\n",
    )
    child = start(
        name,
        "wine",
        "cmd.exe",
        "/d",
        "/c",
        r"C:\Mellow\check.cmd",
        *profile,
        "--exit-after",
        "100",
        env=env,
    )

    def wait_closed(seconds):
        code = child.wait(timeout=seconds)
        status = (
            marker.read_text(encoding="ascii").strip() if marker.is_file() else None
        )
        if not status:
            raise RuntimeError(
                f"Wine exited with code {code} before reporting the browser’s exit code."
            )
        if code != 0 or status != "0":
            raise RuntimeError(
                f"Mellow Next exited with code {status}. Wine returned {code}."
            )

    return child, wait_closed


def check_window(options, start, env, root):
    gpu = options.proton is not None
    scale = options.scale
    profile = [] if options.registration else ["--data", DATA]
    log = root / "peer-1"
    process, wait_closed = browser_process(start, env, profile, "peer-1")

    def alive():
        if process.poll() is not None:
            raise RuntimeError("The browser exited during the display test.")

    def find():
        alive()
        result = sp.run(
            ["xdotool", "search", "--onlyvisible", "--name", "Mellow Next$"],
            check=False,
            capture_output=True,
            timeout=3,
        )
        if result.returncode == 0:
            return result.stdout.strip().decode("ascii")

    def snapshot():
        alive()
        return ImageGrab.grab(xdisplay=os.environ["DISPLAY"])

    def locate():
        window = wait_for(find, 30)
        checked("xdotool", "windowactivate", "--sync", window)
        time.sleep(0.5)
        geometry = dict(
            line.split("=", 1)
            for line in checked("xdotool", "getwindowgeometry", "--shell", window)
            .decode()
            .splitlines()
        )
        left, top, width, height = (
            int(geometry[k]) for k in ("X", "Y", "WIDTH", "HEIGHT")
        )
        return window, left, top, width, height

    window, left, top, width, height = locate()

    def pixel(image, x, y):
        return image.getpixel((left + round(x), top + round(y)))

    def key(combo):
        checked("xdotool", "key", "--clearmodifiers", combo)
        time.sleep(0.25)

    def center(image):
        return pixel(image, width * 0.6, height * 0.5)

    def covered(image):
        return not matches(pixel(image, width * 0.5, height * 0.25), (64, None, 191))

    def loaded():
        image = snapshot()
        return (
            matches(
                pixel(image, 285 * scale, 48 * scale),
                (48 * scale, 80, 219) if gpu else (48, 80, 219),
            )
            and matches(
                pixel(image, width - 52 * scale, height - 52 * scale),
                (229, 48 * scale, 110) if gpu else (229, 48, 110),
            )
            and matches(center(image), (64, None, 191))
            and not covered(image)
        )

    if options.device_sites:

        def restart():
            nonlocal process, wait_closed, window, left, top, width, height
            key("alt+F4")
            wait_closed(18)
            process, wait_closed = browser_process(start, env, profile, "peer-restored")
            window, left, top, width, height = locate()

        drive = Path(env["WINEPREFIX"]) / "drive_c"
        check_site_data(
            options.device_sites,
            key,
            lambda: checked("xdotool", "getwindowname", window).decode().strip(),
            lambda: pixel(snapshot(), width - 64 * scale, 70 * scale),
            restart,
            lambda: set((drive / DATA[3:]).rglob("*.owner")),
        )
        key("alt+F4")
        wait_closed(18)
        assert not list((drive / "users").glob("*/AppData/Local/Chromium/User Data"))
        return

    if options.linked:

        def wait_page():
            def both_ready():
                image = snapshot()
                return all(
                    matches(pixel(image, width * x, height * 0.06), (20, 112, 208))
                    for x in (0.4, 0.8)
                )

            wait_for(both_ready, 25)

        check_linked(
            key,
            left,
            top,
            width,
            height,
            scale,
            wait_page,
            lambda: checked("xdotool", "getwindowname", window).strip(),
        )
        key("alt+F4")
        wait_closed(12)
        return

    if options.login:

        def type_name():
            checked("xdotool", "type", "--delay", "28", "moorhen")

        def background():
            return pixel(snapshot(), width - 70 * scale, 70 * scale)

        def start_login():
            key("ctrl+shift+p")
            key("Down")
            key("Return")

        blue = (73, 121, 188)
        orange = (220, 109, 38)
        with site(
            PRACTICE.encode(), gecko=PRACTICE.replace("#4979bc", "#dc6d26").encode()
        ) as url:
            for engine in ("Chromium", "Gecko"):
                key("ctrl+t")
                checked("xdotool", "type", "--delay", "18", url)
                key("Return")
                wait_for(lambda: matches(background(), blue), 25)
                if engine == "Gecko":
                    key("ctrl+e")
                    key("Down")
                    key("Down")
                    key("Return")
                    wait_for(lambda: matches(background(), orange), 25)
                time.sleep(0.6)
                start_login()
                key("ctrl+r")
                time.sleep(1)
                initial = blue if engine == "Chromium" else orange
                wait_for(lambda color=initial: matches(background(), color))
                type_name()
                time.sleep(0.25)
                assert matches(background(), initial), (
                    f"Typing reached reloaded {engine}"
                )
                key("Escape")
                start_login()
                type_name()
                wait_for(lambda: matches(background(), (145, 98, 195)))
                key("Tab")
                checked("xdotool", "type", "--delay", "28", "river5")
                wait_for(lambda: matches(background(), (37, 172, 130)))
                key("Escape")
                print(f"{engine} kept the sample text on the reviewed page.")
            key("alt+F4")
            key("Right")
            key("Return")
            wait_closed(12)
        return

    if options.wheel:
        with site(WHEEL) as url:
            key("ctrl+t")
            checked("xdotool", "type", "--delay", "18", url)
            key("Return")
            for engine, initial in [
                ("Chromium", (48, 80, 219)),
                ("Gecko", (149, 54, 207)),
            ]:
                if engine == "Gecko":
                    key("ctrl+e")
                    key("Down")
                    key("Down")
                    key("Return")

                def check_color(expected, x=0.6, seconds=10, engine=engine):
                    def sample():
                        return pixel(snapshot(), width * x, height * 0.5)

                    try:
                        wait_for(lambda: matches(sample(), expected), seconds)
                    except Exception:
                        print(f"{engine} expected {expected}, saw {sample()}")
                        print(
                            checked("xdotool", "getwindowname", window).decode().strip()
                        )
                        raise

                def wheel(button, x):
                    checked(
                        "xdotool",
                        "mousemove",
                        str(left + round(width * x)),
                        str(top + round(height * 0.5)),
                        "sleep",
                        "0.1",
                        "click",
                        "--repeat",
                        "3",
                        "--delay",
                        "85",
                        str(button),
                    )

                check_color(initial, seconds=25)
                print(f"{engine} loaded.")
                wheel(5, 0.6)
                check_color((61, 130, 92))
                wheel(4, 0.6)
                check_color(initial)
                # Let the previous wheel transaction end before retargeting.
                time.sleep(1.7)
                wheel(5, 0.9)
                check_color((229, 48, 110), x=0.9)
                check_color(initial)
                wheel(4, 0.9)
                check_color((55, 91, 128), x=0.9)
                print(
                    f"{engine} scrolled the page and a nested region in both directions."
                )
            key("alt+F4")
            wait_closed(12)
        return
    if options.registration:
        check_registration(root, env, key)
    with site(PAGE if gpu else SOFTWARE) as url:
        key("ctrl+t")
        checked("xdotool", "type", "--delay", "18", url)
        key("Return")
        wait_for(loaded, seconds=25)
        print(checked("xdotool", "getwindowname", window).decode().strip())
        print(f"Checked both page corners at {scale}x in a {width}x{height} window.")
        if gpu:
            greens = set()

            def animated():
                rgb = center(snapshot())
                if matches(rgb, (64, None, 191)):
                    greens.add(rgb[1])
                return len(greens) >= 16

            wait_for(animated)
            print(f"Checked {len(greens)} different WebGL frames on the display.")
            wait_for(
                lambda: "Direct3D imports " in log.read_text(errors="replace"),
                seconds=20,
            )
        key("ctrl+l")
        wait_for(lambda: covered(snapshot()))
        key("Escape")
        wait_for(loaded)
        print("Checked Finder above the page.")
        data = log.read_text(errors="replace")
        for line in data.splitlines():
            if line.startswith("Direct3D "):
                print(line)
        if gpu and ("Chromium readback" in data or "Readback texture" in data):
            raise RuntimeError("Unexpected fallback to CPU pixels.")
        if not gpu and "Direct3D texture sharing unavailable" not in data:
            raise RuntimeError("The test did not reach the software fallback.")
        # WINEPREFIX points to a new directory owned by this test. Wine
        # enumerates only its own server's processes.
        if env["WINEPREFIX"] != str(root / "wine"):
            raise RuntimeError("The test lost its private prefix.")
        sp.run(
            ["wine", "taskkill", "/F", "/IM", "mellowcef.exe"],
            cwd=root,
            env=env,
            timeout=10,
            check=True,
            stdout=sp.DEVNULL,
        )
        wait_for(lambda: not loaded())
        before = len(log.read_text(errors="replace"))
        key("ctrl+r")
        wait_for(loaded, seconds=25)
        if gpu:
            greens.clear()
            wait_for(animated)
            wait_for(
                lambda: "Direct3D imports " in log.read_text(errors="replace")[before:],
                seconds=20,
            )
        print("Reloaded the page after terminating the Chromium helper.")
        # A second launch must deliver one Preview to *this* window, with
        # a disposable cookie jar and without navigating the draft away.
        with site(DRAFT) as draft, site(INCOMING) as link:
            key("ctrl+t")
            checked("xdotool", "type", "--delay", "18", draft)
            key("Return")
            wait_for(lambda: matches(center(snapshot()), (55, 91, 128)))
            time.sleep(0.25)
            checked("xdotool", "type", "--delay", "24", "Marble Ridge")
            wait_for(lambda: matches(center(snapshot()), (61, 130, 92)))
            sp.run(
                ["wine", APP, *profile, "--preview", link],
                env=env,
                cwd=root,
                check=True,
                timeout=12,
            )
            wait_for(lambda: matches(center(snapshot()), (238, 175, 54)))
            assert checked("xdotool", "getwindowname", window).startswith(b"Preview ")
            key("Escape")
            wait_for(lambda: matches(center(snapshot()), (61, 130, 92)))
            print(
                "Preview opened without the site's cookie. Escape restored the draft."
            )

            def confirming():
                return checked("xdotool", "getwindowname", window).startswith(
                    b"Close this window?"
                )

            key("alt+F4")
            wait_for(confirming)
            key("alt+F4")
            assert confirming()
            key("Return")
            wait_for(lambda: not confirming())
            wait_for(lambda: matches(center(snapshot()), (61, 130, 92)))
            key("ctrl+q")
            wait_for(confirming)
            key("Escape")
            wait_for(lambda: not confirming())
            wait_for(lambda: matches(center(snapshot()), (61, 130, 92)))
            # The close button in the sidebar uses native WM_CLOSE.
            checked(
                "xdotool",
                "mousemove",
                str(left + round(212 * scale)),
                str(top + round(24 * scale)),
                "click",
                "1",
            )
            wait_for(confirming)
            key("Right")
            key("Return")
            print(
                "Checked Alt+F4, Ctrl+Q and the sidebar close button with a live draft."
            )
        wait_closed(12)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument(
        "--gecko-compositor",
        action="store_true",
        help="Replace the ZIP’s Gecko runtime with the local WebRender build.",
    )
    parser.add_argument(
        "--gecko-textures",
        action="store_true",
        help="Require Direct3D imports from the local Gecko compositor.",
    )
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--device-sites", choices=["Chromium", "Gecko"])
    mode.add_argument("--linked", action="store_true")
    mode.add_argument("--wheel", action="store_true")
    mode.add_argument("--login", action="store_true")
    parser.add_argument(
        "--system-wine",
        action="store_true",
        help="Run a two-engine test with system Wine and Proton’s DXVK.",
    )
    mode.add_argument("--registration", action="store_true")
    parser.add_argument("--proton", type=Path, help="Proton files directory with DXVK.")
    parser.add_argument("--scale", type=float, choices=[1, 1.25, 1.5, 2], default=1)
    args = parser.parse_args()
    if args.system_wine and not (
        args.proton and (args.wheel or args.login or args.linked or args.device_sites)
    ):
        parser.error(
            "Use --system-wine with --proton and --wheel, --linked, --login or --device-sites."
        )
    if args.gecko_textures and not (
        args.gecko_compositor
        and args.proton
        and not args.system_wine
        and (args.wheel or args.login or args.device_sites == "Gecko")
    ):
        parser.error(
            "Use --gecko-textures with --gecko-compositor and --proton, "
            "plus --wheel, --login or --device-sites Gecko."
        )
    if args.proton and not os.environ.get("MELLOW_TEST_RENDER_NODE"):
        parser.error("Set MELLOW_TEST_RENDER_NODE to the DRM render node.")
    if args.proton:
        args.proton = args.proton.resolve(strict=True)
    args.archive = args.archive.resolve(strict=True)
    measure = args.gecko_textures and args.wheel
    if measure:
        binary = runpy.run_path(ROOT / "scripts/windows-smoke.py")["test_binary"]()
    w, h = round(1440 * args.scale), round(918 * args.scale)
    with tempfile.TemporaryDirectory(prefix="mellow-windows-") as work:
        root = Path(work).resolve()
        (root / "home").mkdir(mode=0o700)
        with headless_display(root, w, h) as start:
            start_x(root, start, args.proton, w, h)
            with prepare(
                args.proton,
                args.archive,
                root,
                args.scale,
                args.system_wine,
                args.gecko_compositor,
            ) as env:
                if args.gecko_textures:
                    # Leave Chromium on CPU frames. Every recorded
                    # texture must have come from Gecko.
                    env.update(MELLOW_ACCELERATED="", MELLOW_GECKO_D3D11="1")
                    gecko_version(root, env)
                    if measure:
                        check_gecko_frames(root, env, binary)
                check_window(args, start, env, root)
                if args.gecko_textures:
                    data = (root / "peer-1").read_text(errors="replace")
                    if "Direct3D texture " not in data or "Readback texture" in data:
                        raise RuntimeError("Gecko did not use direct texture imports.")
                    print("Confirmed direct Gecko texture imports in the GPUI window.")
