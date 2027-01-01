#!/usr/bin/env python3
"""Exercise the GPUI window from a local Windows build in a private Wine prefix."""

import argparse
import os
import re
import runpy
import shutil
import subprocess as sp
import tempfile
from release_jobs import disk
import time
from contextlib import contextmanager
from pathlib import Path
from zipfile import ZipFile

from PIL import ImageGrab
from typing_test import PRACTICE
from wayland_test import ROOT, checked, headless_display, wait_for
from webgl_test import PAGE, matches, site
from x11_test import (
    check_fullscreen,
    check_following,
    check_linked,
    check_menu,
    check_typing,
    check_site_data,
    check_wheel,
    client_rect,
    locate,
    start_x,
)

SOFTWARE = b"""<!doctype html>
<title>Software fallback</title>
<style>body{background:#4033bf}
div{position:fixed;width:95px;height:95px}
#blue{top:0;left:0;background:#3050db}
#pink{bottom:0;right:0;background:#e5306e}</style>
<div id=blue></div><div id=pink></div>"""


APP = r"C:\Mellow\mellow-desktop.exe"
DATA = "C:\\" + "browser-profile-" * 8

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


@contextmanager
def prepare(files, archive, root, scale, system_wine=False, compositor=False, ubo=False):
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
            archive, folder, compositor, ubo
        )
        if compositor:
            env["MELLOW_GECKO_COMPOSITOR"] = "1"
        with ZipFile(archive) as source:
            # Only ordinary local builds. Never join a configured trial.
            source.extract("mellow-desktop.exe", folder)
            # Keep the actual engine menu order in a combined package.
            # Native CI launches Ladybird. Wine can still verify discovery.
            if ubo and "mellow-ladybird-browser.exe" in source.namelist():
                packaging = runpy.run_path(ROOT / "scripts/windows-zip.py")
                packaging["verify_ladybird_archive"](source, source.read("mellow-desktop.exe"))
                source.extract("mellow-ladybird-browser.exe", folder)
                for name in packaging["LADYBIRD"]["RUNTIME"]:
                    source.extract("ladybird/" + name, folder)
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


def chromium_folder(folder):
    return "cef-ubo" if (folder / "cef-ubo").is_dir() else "cef"


def check_frames(root, env, executable, options):
    folder = root / "wine/drive_c/Mellow"
    shutil.copyfile(executable, folder / "test.exe")
    engines = {
        **env,
        "MELLOW_GECKO": r"C:\Mellow\gecko\firefox.exe",
        "MELLOW_CEF_OSR": rf"C:\Mellow\{chromium_folder(folder)}\mellowcef.exe",
    }

    def run(case, **overrides):
        result = sp.run(
            [
                "wine",
                r"C:\Mellow\test.exe",
                case,
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ],
            cwd=folder,
            env={**engines, **overrides},
            stdout=sp.PIPE,
            stderr=sp.STDOUT,
            timeout=120,
            check=False,
        )
        output = result.stdout.decode(errors="replace")
        print(output, flush=True)
        if result.returncode:
            if (
                options.allow_warm_start
                and case == "gecko_wheel"
                and result.returncode == 101
                and "Error: Gecko stopped (exit code: 0xc0000005)." in output
            ):
                print("First Gecko launch failed. Testing subsequent launches only.")
                return
            result.check_returncode()
        if "test result: ok. 1 passed;" not in output:
            raise RuntimeError(f"The test binary did not run {case}.")
        if (
            options.expect_pixels
            and case.endswith("_animation")
            and (not fallback_once(output) or output.count(" | 0 textures | ") != 3)
        ):
            raise RuntimeError(f"{case} did not fall back to pixel frames.")

    # A --version query can fail even when a real browser launch would
    # succeed. Exercise the normal host protocol before measuring textures.
    run("gecko_wheel", MELLOW_ACCELERATED="", MELLOW_GECKO_D3D11="")
    if options.wheel:
        run("graphics::gecko_animation")
        run("graphics::gecko_animation_sibling")
        if options.expect_pixels:
            run("graphics::browser_animation")
            run("graphics::browser_animation_sibling")


def fallback_once(log):
    return log.count("Direct3D texture sharing unavailable.") == 1


def check_imports(log, expect_pixels):
    direct = re.search(r"Direct3D texture \d+ \d+x\d+", log)
    if expect_pixels:
        if direct or "Readback texture" in log or not fallback_once(log):
            raise RuntimeError("The window did not use the pixel fallback.")
        print("Both engines used pixels after one failed texture check.")
    else:
        if not direct or "Readback texture" in log:
            raise RuntimeError("Gecko did not use direct texture imports.")
        print("Confirmed direct Gecko texture imports in the GPUI window.")


def check_engines(root, env):
    folder = root / "wine/drive_c/Mellow"
    result = sp.run(
        ["wine", APP, "--check-engines"],
        cwd=folder,
        env=env,
        stdout=sp.PIPE,
        timeout=180,
        check=False,
    )
    report = result.stdout.decode().strip()
    print(report)
    result.check_returncode()
    assert "Engine checks" in report and "Failed" not in report
    for name in ("Chromium", "Gecko"):
        assert any(
            row.startswith(name + " ") and "Passed" in row
            for row in report.splitlines()
        ), report
        # A working test under Wine is not evidence of a native sandbox.
        assert re.search(
            rf"^{name} · integrity=[a-z ]+ \(\d+\), "
            r"restricted token=(?:true|false), AppContainer=(?:true|false)$",
            report,
            re.MULTILINE,
        ), report
    assert not list((root / "wine/drive_c/users").glob("*/.mellow-next"))
    assert not list((root / "wine/drive_c").rglob("mellow-check-*"))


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
    if options.sound:
        env["PULSE_SERVER"] = "unix:/run/sound/pulse/native"
    if options.saved_setting or options.graphics:
        env.pop("MELLOW_ACCELERATED", None)
        first, closed = browser_process(start, env, profile, "peer-1")

        def starting():
            if first.poll() is not None:
                raise RuntimeError("The browser exited before opening Settings.")

        locate(starting)
        checked("xdotool", "key", "--clearmodifiers", "ctrl+t")
        checked("xdotool", "type", "--delay", "18", "> hardware acceleration")
        checked("xdotool", "key", "--delay", "320", "Return", "Return", "alt+F4")
        closed(15)
    process, wait_closed = browser_process(start, env, profile, "peer-1")

    def alive():
        if process.poll() is not None:
            raise RuntimeError("The browser exited during the display test.")

    def snapshot():
        alive()
        return ImageGrab.grab(xdisplay=os.environ["DISPLAY"])

    window, left, top, width, height = locate(alive)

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

    if options.tools:
        with (
            site(b'<!doctype html><title>Tools lake</title><body style="background:#375b80">') as lake,
            site(b'<!doctype html><title>Tools ridge</title><body style="background:#3d825c">') as ridge,
        ):
            def navigate(combo, url, title, color):
                checked("xdotool", "key", "--clearmodifiers", combo)
                checked("xdotool", "type", "--delay", "18", url)
                checked("xdotool", "key", "--clearmodifiers", "Return")
                wait_for(
                    lambda: matches(center(snapshot()), color)
                    and checked("xdotool", "getwindowname", window).startswith(title),
                    25,
                )

            def tools_window():
                result = sp.run(
                    ["xdotool", "search", "--onlyvisible", "--name", "^DevTools - "],
                    capture_output=True, check=False, timeout=3,
                )
                return result.stdout.strip() if result.returncode == 0 else None

            navigate("ctrl+t", lake, b"Tools lake", (55, 91, 128))
            for _ in range(3):
                key("F12")
                wait_for(tools_window, 25)
                # Close it from the browser, as on Linux. Wine can leave the
                # tools window above the focused browser without giving it keys.
                checked(
                    "xdotool", "mousemove", str(left + width - 120), str(top + 120),
                    "click", "1",
                )
                wait_for(
                    lambda: checked("xdotool", "getwindowfocus", "getwindowname")
                    .startswith(b"Tools lake")
                )
                checked("xdotool", "key", "--clearmodifiers", "ctrl+shift+i")
                wait_for(lambda: not tools_window())

            # The first shortcut must work immediately after the tools close.
            navigate("ctrl+l", ridge, b"Tools ridge", (61, 130, 92))
            navigate("ctrl+l", lake, b"Tools lake", (55, 91, 128))
            # The browser can close a native shell that never processes
            # input. Exercise the tools window's own message loop too.
            key("F12")
            tool = wait_for(tools_window, 25).split()[0].decode()
            x, y, w, h = client_rect(tool)

            def focus_tools():
                checked("xdotool", "mousemove", str(x + w // 3), str(y + h // 3), "click", "1")
                return checked("xdotool", "getwindowfocus", "getwindowname").startswith(b"DevTools - ")

            wait_for(focus_tools)
            key("ctrl+w")
            wait_for(lambda: not tools_window())
            wait_for(
                lambda: checked("xdotool", "getwindowfocus", "getwindowname")
                .startswith(b"Tools lake")
            )
            navigate("ctrl+l", ridge, b"Tools ridge", (61, 130, 92))
            print("Developer Tools accepted a click and Ctrl+W. Ctrl+L still worked in the browser.")
        key("alt+F4")
        wait_closed(12)
        return

    if options.sound:
        sound = runpy.run_path(ROOT / "scripts/audio-window.py")
        sound["wine_sound"](
            options.sound, key, window, left, top, width, height, snapshot
        )
        key("alt+F4")
        wait_closed(12)
        return

    if options.video:
        from video_test import windows_playback

        windows_playback(options, root, key, window, snapshot)
        if gpu and "Direct3D imports " not in log.read_text(errors="replace"):
            raise RuntimeError("The test did not use Direct3D imports.")
        key("alt+F4")
        wait_closed(12)
        return

    if options.fullscreen:
        check_fullscreen(
            options.fullscreen, key, window, left, top, width, height, scale, snapshot
        )
        key("alt+F4")
        wait_closed(12)
        return

    if options.device_sites:

        def restart():
            nonlocal process, wait_closed, window, left, top, width, height
            key("alt+F4")
            wait_closed(18)
            process, wait_closed = browser_process(start, env, profile, "peer-restored")
            window, left, top, width, height = locate(alive)

        drive = Path(env["WINEPREFIX"]) / "drive_c"
        check_site_data(
            options.device_sites,
            key,
            lambda: checked("xdotool", "getwindowname", window).decode().strip(),
            lambda: pixel(snapshot(), width - 64 * scale, 70 * scale),
            restart,
            drive / DATA[3:],
        )
        key("alt+F4")
        wait_closed(18)
        assert not list((drive / "users").glob("*/AppData/Local/Chromium/User Data"))
        return

    if options.ubo:
        checks = runpy.run_path(ROOT / "scripts/browser-smoke.py")

        def shade(name):
            expected = tuple(bytes.fromhex(checks[name]))
            wait_for(lambda: matches(center(snapshot()), expected), 30)

        def enter(value):
            key("ctrl+t")
            checked("xdotool", "type", "--delay", "18", value)
            key("Return")

        def engine(index):
            key("ctrl+e")
            for _ in range(index):
                key("Down")
            key("Return")

        def logger():
            # The pinned extension's blue filter above the request list.
            area = tuple(
                round(start + offset * scale)
                for start, offset in ((left, 240), (top, 10), (left, 610), (top, 140))
            )
            return snapshot().crop(area).tobytes().count(bytes.fromhex("2d75db")) >= 48

        with checks["site"]() as (base, visits, _):
            enter(base + "/entry")
            shade("BLUE")
            enter(base + "/article?state")
            shade("GREEN")
            enter("> logger")
            wait_for(logger, 20)
            key("Escape")
            shade("GREEN")
            # Inherit, Chromium and Gecko are the first three choices. Gecko
            # has its own site data. Coming back finds the first sign-in.
            engine(2)
            shade("PLUM")
            engine(1)
            shade("GREEN")
            assert visits["/article?state"] == 3, visits
        key("alt+F4")
        wait_closed(15)
        print("Chromium opened the uBlock Origin logger and kept its site data.")
        return

    if options.linked:

        def wait_page():
            def both_ready():
                image = snapshot()
                return all(
                    matches(pixel(image, width * x, height * 0.06), (20, 112, 208))
                    for x in (0.4, 0.8)
                )

            try:
                wait_for(both_ready, 25)
            except TimeoutError as error:
                image = snapshot()
                colors = [pixel(image, width * x, height * 0.06) for x in (0.4, 0.8)]
                error.add_note(f"Comparison pane colors at {width}×{height}: {colors}")
                raise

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
                key("Tab")
                time.sleep(0.18)
                type_name()
                time.sleep(0.25)
                assert matches(background(), (37, 172, 130)), (
                    f"Sign-in typed into notes in {engine}"
                )
                key("Escape")
                type_name()
                wait_for(lambda: matches(background(), (130, 81, 171)))
                print(f"{engine} kept the sample text on the reviewed page.")
            key("alt+F4")
            key("Right")
            key("Return")
            wait_closed(12)
        return

    if options.wheel:
        check_wheel(key, left, top, width, height, window, snapshot, pixel)
        key("alt+F4")
        wait_closed(12)
        return

    if options.following:
        check_following(
            key,
            left,
            top,
            width,
            height,
            scale,
            lambda: checked("xdotool", "getwindowname", window).strip(),
        )
        key("alt+F4")
        wait_closed(12)
        return

    if options.typing:
        check_typing(key, window, snapshot, compare=True)
    if options.menu:
        check_menu(key, window, width, height, snapshot, pixel)
    if options.menu or options.typing:
        key("alt+F4")
        wait_for(
            lambda: checked("xdotool", "getwindowname", window).startswith(
                b"Close this window?"
            )
        )
        key("Right")
        key("Return")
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
        if options.graphics:
            # A static document can have just one paint. Check that the first
            # view's last in-flight frame never replaces the second view.
            with site(
                b'<!doctype html><title>Quarry</title><body style="background:#375b80">'
            ) as still:
                for _ in range(3):
                    key("ctrl+t")
                    checked("xdotool", "type", "--delay", "18", still)
                    key("Return")
                    wait_for(lambda: matches(center(snapshot()), (55, 91, 128)))
                    assert checked("xdotool", "getwindowname", window).startswith(
                        b"Quarry"
                    )
                    key("ctrl+w")
                    wait_for(loaded)
                    greens.clear()
                    wait_for(animated)
            print("Switched between a still page and an animated page three times.")
            key("alt+F4")
            wait_closed(12)
            return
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
            if options.registration:
                sp.run(["wine", APP], env=env, cwd=root, check=True, timeout=12)
                assert matches(center(snapshot()), (61, 130, 92))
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
        "--failure-frame",
        type=Path,
        help="Save a PNG of the private test display if the window test fails",
    )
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
    parser.add_argument(
        "--allow-warm-start",
        action="store_true",
        help="Continue the texture test after Proton’s first Gecko launch fails with 0xc0000005.",
    )
    parser.add_argument(
        "--expect-pixels",
        action="store_true",
        help="Request texture sharing in both engines and check for the pixel fallback.",
    )
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--device-sites", choices=["Chromium", "Gecko"])
    mode.add_argument("--fullscreen", choices=("Chromium", "Gecko"))
    mode.add_argument("--video", choices=("Chromium", "Gecko"))
    parser.add_argument("--fps", type=int, choices=[24, 30, 60], default=30)
    parser.add_argument("--seconds", type=int, choices=range(5, 31), default=8)
    mode.add_argument("--sound", choices=("Chromium", "Gecko"))
    mode.add_argument("--linked", action="store_true")
    mode.add_argument("--ubo", action="store_true")
    mode.add_argument("--wheel", action="store_true")
    mode.add_argument("--tools", action="store_true", help="Navigate after closing Developer Tools.")
    mode.add_argument("--menu", action="store_true", help="Check tab and folder menus from the keyboard.")
    mode.add_argument(
        "--following",
        action="store_true",
        help="Check what a new comparison repeats before and after turning on mirroring.",
    )
    mode.add_argument(
        "--typing",
        action="store_true",
        help="Type in new and older tabs without clicking the page, also after a dropdown, Finder or a comparison closes.",
    )
    mode.add_argument("--engine-checks", action="store_true")
    mode.add_argument("--login", action="store_true")
    parser.add_argument(
        "--system-wine",
        action="store_true",
        help="Run a two-engine test with system Wine and Proton’s DXVK.",
    )
    mode.add_argument("--registration", action="store_true")
    mode.add_argument("--saved-setting", action="store_true")
    mode.add_argument(
        "--graphics",
        action="store_true",
        help="Test the saved setting, GPU recovery and tab switching. Skip the form check.",
    )
    parser.add_argument("--proton", type=Path, help="Proton files directory with DXVK.")
    parser.add_argument("--scale", type=float, choices=[1, 1.25, 1.5, 2], default=1)
    args = parser.parse_args()
    if args.video == "Gecko" and args.proton:
        parser.error("Use --video Gecko with system Wine.")
    if args.graphics and not args.proton:
        parser.error("Use --graphics with --proton.")
    if args.sound and (
        os.environ.get("MELLOW_NULL_SINK") != "check"
        or not Path("/run/sound/pulse/native").is_socket()
        or Path("/dev/snd").exists()
    ):
        parser.error("Run the sound test through scripts/test-audio.sh.")
    if args.system_wine and not (
        args.proton
        and (
            args.wheel
            or args.menu
            or args.login
            or args.linked
            or args.device_sites
        )
    ):
        parser.error(
            "Use --system-wine with --proton and --wheel, --menu, --linked, --login or --device-sites."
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
    if args.allow_warm_start and not args.gecko_textures:
        parser.error("Use --allow-warm-start with --gecko-textures.")
    if args.expect_pixels and not (
        args.system_wine and args.gecko_compositor and args.wheel
    ):
        parser.error(
            "Use --expect-pixels with --system-wine, --gecko-compositor and --wheel."
        )
    if args.proton and not os.environ.get("MELLOW_TEST_RENDER_NODE"):
        parser.error("Set MELLOW_TEST_RENDER_NODE to the DRM render node.")
    if args.proton:
        args.proton = args.proton.resolve(strict=True)
    args.archive = args.archive.resolve(strict=True)
    measure = args.gecko_textures or args.expect_pixels
    if measure:
        binary = runpy.run_path(ROOT / "scripts/windows-smoke.py")["test_binary"]()
    if args.video:
        w, h = 1920, 1080
    else:
        w, h = round(1440 * args.scale), round(918 * args.scale)
    with tempfile.TemporaryDirectory(dir=disk(), prefix="mw-") as work:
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
                args.ubo,
            ) as env:
                if args.gecko_textures:
                    # Leave Chromium on CPU frames. Every recorded
                    # texture must have come from Gecko.
                    env.update(MELLOW_ACCELERATED="", MELLOW_GECKO_D3D11="1")
                elif args.expect_pixels:
                    env.update(
                        MELLOW_ACCELERATED="shared", MELLOW_TEST_EXPECT_PIXELS="1"
                    )
                if measure:
                    check_frames(root, env, binary, args)
                if args.engine_checks:
                    check_engines(root, env)
                else:
                    try:
                        check_window(args, start, env, root)
                    except Exception as error:
                        if args.failure_frame is not None:
                            try:
                                frame = ImageGrab.grab(xdisplay=os.environ["DISPLAY"])
                                with args.failure_frame.open("xb") as file:
                                    frame.save(file, format="PNG")
                            except (OSError, KeyError) as capture_error:
                                error.add_note(
                                    f"Could not save the test display capture ({capture_error})."
                                )
                        raise
                if measure:
                    check_imports(
                        (root / "peer-1").read_text(errors="replace"),
                        args.expect_pixels,
                    )
    print("Window check passed.")
