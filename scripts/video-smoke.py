#!/usr/bin/env python3
"""Check sustained full-screen playback in a real desktop window on private Sway."""

import argparse
import os
import tempfile
from pathlib import Path

from video_test import HEIGHT, WIDTH, measure, sample_points, site
from wayland_test import (
    BIN,
    checked,
    close_window,
    default_engine,
    key,
    private_display,
    wait_for,
    windows,
)


def run(root, engine, fps, seconds, gpu):
    def window():
        return next(iter(windows("app.mellownext")), {})

    def playing():
        title = window().get("name", "")
        if title.startswith("Video error"):
            raise RuntimeError("The engine could not play the VP9 clip.")
        return title.startswith("Playing")

    def fullscreen():
        return window().get("fullscreen_mode")

    def restored():
        current = window()
        return current and not current["fullscreen_mode"]

    points = sample_points(WIDTH)

    def sample():
        # Read a strip of the compositor output. Sampling only the center
        # of each block tolerates video compression and fractional scaling.
        row = checked("grim", "-g", f"0,{HEIGHT // 2} {WIDTH}x1", "-t", "ppm", "-")
        pixels = row.split(b"\n", 3)[-1]
        assert len(pixels) == WIDTH * 3
        return [pixels[x * 3 : x * 3 + 3] for x in points]

    with (
        site(root, fps, seconds, engine) as (url, reports),
        private_display(root, 2, WIDTH // 2, HEIGHT) as (start, profiles),
    ):
        env = dict(
            os.environ,
            MELLOW_ACCELERATED="shared" if gpu else "0",
            MELLOW_GRAPHICS_TRACE="1",
        )
        if gpu and engine == "Gecko":
            env["MELLOW_GECKO_RENDER_NODE"] = env["MELLOW_TEST_RENDER_NODE"]
        process = start(
            "peer-1",
            BIN / "mellow-desktop",
            "--data",
            root / "browser",
            "--profile",
            profiles / "peer-1.mellow.json",
            env=env,
        )
        wait_for(window)
        checked("wtype", "-s", "350", "-k", "Escape")
        if engine != "Chromium":
            default_engine(engine == "Gecko", webkit=engine == "WebKit")
        key("t", value=url)
        wait_for(playing, seconds=25)
        checked("wtype", "-s", "200", "-k", "f")
        wait_for(fullscreen)
        measure(reports, sample, seconds, fps)
        checked("wtype", "-k", "Escape")
        wait_for(restored)
        close_window(process.pid)
        if process.wait(timeout=12):
            raise RuntimeError("The browser exited with an error.")
        print("Escape restored the sidebar.")
        data = (root / "peer-1").read_text(errors="replace")
        for line in data.splitlines():
            if line.startswith(("Vulkan imports ", "Readback imports ")):
                print(line)
        if any(value in data for value in ("panicked at", "VUID-", "Validation Error")):
            raise RuntimeError("A graphics check failed.")
        if gpu and "Vulkan texture " not in data:
            raise RuntimeError("The test did not use Vulkan imports.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--engine", choices=["Chromium", "Gecko", "WebKit"], default="Chromium"
    )
    parser.add_argument("--fps", type=int, choices=[24, 30, 60], default=30)
    parser.add_argument("--seconds", type=int, choices=range(5, 31), default=8)
    parser.add_argument("--gpu", action="store_true")
    args = parser.parse_args()
    if args.gpu and (
        args.engine == "WebKit" or not os.environ.get("MELLOW_TEST_RENDER_NODE")
    ):
        parser.error(
            "Use --gpu with Chromium or Gecko and set MELLOW_TEST_RENDER_NODE."
        )
    print(f"{args.engine} · {WIDTH} × {HEIGHT} · {args.fps} fps")
    with tempfile.TemporaryDirectory(prefix="mellow-playback-") as directory:
        run(Path(directory), args.engine, args.fps, args.seconds, args.gpu)
