#!/usr/bin/env python3
"""Check an animated WebGL page through the GPUI window on private Sway."""

import argparse
import os
import re
import tempfile
from pathlib import Path
from urllib.parse import urlsplit

from wayland_test import (
    BIN,
    checked,
    close_window,
    default_engine,
    gecko_executable,
    key,
    private_display,
    renderer_children,
    sway,
    wait_for,
    windows,
)
from webgl_test import matches, site


def pixel(x, y):
    return checked("grim", "-g", f"{x},{y} 1x1", "-t", "ppm", "-")[-3:]


def window():
    return next(iter(windows("app.mellownext")), None)


def inspect(path):
    data = path.read_text(errors="replace")
    if any(
        v in data for v in ("Validation Error", "VUID-", "panicked at", "ERROR / SPEC")
    ):
        raise RuntimeError("Renderer failure", data[-1200:])
    return data


def exercise_scale(scale, log, mode, timings):
    width, height = int(1440 * scale), int(918 * scale)
    if not all(
        r["success"]
        for r in sway(
            "output",
            "HEADLESS-1",
            "mode",
            f"{width}x{height}",
            "scale",
            str(scale),
        )
    ):
        raise RuntimeError("Could not change output scale.")
    wait_for(lambda: window()["rect"]["width"] == 1440)
    wait_for(lambda: matches(pixel(285, 55), (48 * scale, 80, 219)))
    wait_for(lambda: matches(pixel(1380, 855), (229, 48 * scale, 110)))
    samples = set()

    def motion():
        rgb = pixel(837, 530)
        if matches(rgb, (64, None, 191)):
            samples.add(rgb[1])
        return len(samples) >= 16

    wait_for(motion)
    print(
        f"{scale}x. Verified both corners, orientation and {len(samples)} different WebGL frames on the display."
    )
    if timings:
        # Each grim snapshot includes compositor work. Discard its sampling
        # window before measuring 120 imports with no screen capture running.
        before = len(inspect(log))

        def reading():
            for row in inspect(log)[before:].splitlines():
                match = re.fullmatch(rf"{mode} imports [0-9]+ (\d+)x(\d+) .*", row)
                if (
                    match
                    and abs(int(match[1]) - 1201 * scale) < 3
                    and abs(int(match[2]) - 904 * scale) < 3
                ):
                    return row

        wait_for(reading, seconds=30)
        before = len(inspect(log))
        print(wait_for(reading, seconds=30))
    checked("wtype", "-M", "ctrl", "-k", "l", "-m", "ctrl")
    wait_for(lambda: not matches(pixel(720, 240), (64, None, 191)))
    checked("wtype", "-k", "Escape")
    wait_for(lambda: matches(pixel(720, 240), (64, None, 191)))


def select_acceleration(enabled):
    key("t", value="> hardware acceleration")
    move = [] if enabled else ["-k", "Down", "-s", "120"]
    checked("wtype", "-s", "200", *move, "-k", "Return", "-s", "300")


def quit_window(process):
    close_window(process.pid)
    if process.wait(timeout=12):
        raise RuntimeError("The browser exited with an error.")
    wait_for(lambda: window() is None)


def software_session(start, name, args, env, url):
    process = start(name, *args, env=env)
    log = Path(env["XDG_RUNTIME_DIR"]) / name
    try:
        wait_for(window)
        checked("wtype", "-s", "300", "-k", "Escape")
        key("t", value=url)
        wait_for(lambda: (window() or {}).get("name", "").startswith("WebGL"), seconds=20)
        checked("wtype", "-s", "900", "-k", "Escape")
    except Exception:
        print(name, process.poll(), log.read_text(errors="replace")[-1400:])
        raise
    data = inspect(log)
    for marker in [
        "Vulkan texture ",
        "Readback texture ",
        "Wayland GPU compositor ready",
    ]:
        if marker in data:
            raise RuntimeError(
                "Page buffers still used the GPU after disabling acceleration."
            )
    quit_window(process)


def animate(root, options):
    with (
        site() as url,
        private_display(root, 2, 720, 918) as (start, profiles),
    ):
        env = dict(os.environ, MELLOW_ACCELERATED="shared", MELLOW_GRAPHICS_TRACE="1")
        if options.ladybird:
            env.update(
                MELLOW_LADYBIRD_SITE_PORT=str(urlsplit(url).port),
                MELLOW_LADYBIRD_TEXTURES="1",
            )
        if options.gecko:
            env.update(MELLOW_GECKO_RENDER_NODE=env["MELLOW_TEST_RENDER_NODE"])
        if options.validate:
            env.update(VK_INSTANCE_LAYERS="VK_LAYER_KHRONOS_validation")
            if options.ladybird:
                env.update(MELLOW_LADYBIRD_VALIDATE="1")
        if options.window_icd:
            env.update(VK_DRIVER_FILES=str(options.window_icd.resolve(strict=True)))
        log = root / "peer-1"
        args = (
            BIN / "mellow-desktop",
            "--data",
            root / "browser",
            "--profile",
            profiles / "peer-1.mellow.json",
        )
        if options.saved_setting or options.default_setting:
            for name in ("MELLOW_ACCELERATED", "MELLOW_GECKO_RENDER_NODE"):
                env.pop(name, None)
        if options.saved_setting:
            setup = start("set-graphics", *args, env=env)
            wait_for(window)
            select_acceleration(True)
            quit_window(setup)
            software_session(
                start, "override", args, {**env, "MELLOW_ACCELERATED": "0"}, url
            )
        process = start("peer-1", *args, env=env)
        wait_for(window)
        if options.gecko:
            default_engine(True)
        checked(
            "wtype",
            "-s",
            "250",
            "-M",
            "ctrl",
            "-k",
            "t",
            "-m",
            "ctrl",
            "-s",
            "100",
            "-d",
            "5",
            url,
            "-s",
            "50",
            "-k",
            "Return",
        )
        wait_for(lambda: window()["name"].startswith("WebGL2 "), seconds=20)
        print(window()["name"])
        if options.ladybird:
            helper = Path(env["MELLOW_LADYBIRD"]).resolve(strict=True)
            assert len(renderer_children(process, helper)) == 1
            assert env["MELLOW_RENDERER_MATCH"] in window()["name"]
            if options.validate:
                marker = 'Inserted device layer "VK_LAYER_KHRONOS_validation"'
                wait_for(lambda: marker in inspect(log))
        if options.gecko:
            helper = Path(env.get("MELLOW_GECKO", BIN / "gecko/firefox")).resolve(
                strict=True
            )
            helper = gecko_executable(helper)
            assert len(renderer_children(process, helper)) == 1
            assert "llvmpipe" not in window()["name"].lower()
            wait_for(lambda: "Wayland client DMA-BUF imported" in inspect(log))
        mode = "Readback" if options.expect_readback else "Vulkan"
        wait_for(lambda: mode + " texture " in inspect(log))
        counts = []
        for scale in [1, 1.5, 2, 1]:
            exercise_scale(scale, log, mode, options.timings)
            counts.append(sum(1 for _ in Path(f"/proc/{process.pid}/fd").iterdir()))
        if counts[-1] > counts[0] + 24:
            raise RuntimeError("Too many open descriptors after rescaling.", counts)
        print(f"Open descriptors after each scale pass {counts}")
        data = inspect(log)
        if not options.expect_readback and (
            "Chromium readback" in data or "Readback texture" in data
        ):
            raise RuntimeError("Unexpected fallback.", data[-500:])
        if process.poll() is not None:
            raise RuntimeError("The browser exited during the scale test.")
        print("Opened and dismissed Finder over the page at each scale.")
        if options.saved_setting:
            select_acceleration(False)
            quit_window(process)
            software_session(start, "disabled", args, env, url)
            print(
                "Checked the saved graphics setting, launch override and return to software rendering after restart."
            )
    inspect(log)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--window-icd",
        type=Path,
        help="Use a different Vulkan driver for the shell alone.",
    )
    parser.add_argument("--expect-readback", action="store_true")
    parser.add_argument("--validate", action="store_true")
    parser.add_argument("--timings", action="store_true")
    setting = parser.add_mutually_exclusive_group()
    setting.add_argument("--saved-setting", action="store_true")
    setting.add_argument("--default-setting", action="store_true")
    engine = parser.add_mutually_exclusive_group()
    engine.add_argument("--ladybird", action="store_true")
    engine.add_argument("--gecko", action="store_true")
    args = parser.parse_args()
    if (args.saved_setting or args.default_setting) and args.ladybird:
        parser.error("Choose Chromium or Gecko to check the desktop setting.")
    if not os.environ.get("MELLOW_TEST_RENDER_NODE"):
        parser.error("Set MELLOW_TEST_RENDER_NODE to the DRM render node.")
    with tempfile.TemporaryDirectory(prefix="mellow-gpu-") as directory:
        animate(Path(directory), args)
