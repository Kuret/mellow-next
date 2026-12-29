#!/usr/bin/env python3
"""Drag a floating browser window by all four sides and corners on a private Sway display."""

import subprocess as sp
import tempfile
import time
from pathlib import Path

from wayland_test import (
    BIN,
    ROOT,
    close_window,
    has_pointer,
    private_display,
    sway,
    wait_for,
    windows,
)

SIZE = (1600, 1000)
INITIAL = (267, 137, 1060, 720)


def float_window(pid):
    x, y, w, h = INITIAL
    results = sway(
        f"[pid={pid}] floating enable, border csd, "
        f"resize set width {w} px height {h} px, move position {x} px {y} px"
    )
    if not all(row["success"] for row in results):
        raise RuntimeError("Could not float the test window.", results)


def run(root):
    width, height = SIZE
    with private_display(root, 2, width // 2, height) as (start, profiles):
        pointer = start(
            "pointer", ROOT / "target/debug/examples/smoke-pointer", root, stdin=sp.PIPE
        )
        wait_for(lambda: pointer.poll() is not None or has_pointer())
        assert pointer.poll() is None

        def send(action):
            pointer.stdin.write((action + "\n").encode())
            pointer.stdin.flush()
            time.sleep(0.08)

        browser = start(
            "peer-1",
            BIN / "mellow-desktop",
            "--data",
            root / "db",
            "--profile",
            profiles / "peer-1.mellow.json",
        )

        def rect():
            tree = windows("app.mellownext")
            if tree:
                box = tree[0]["rect"]
                return tuple(box[k] for k in ("x", "y", "width", "height"))

        # Allow the initial tiled configure to settle before resizing.
        wait_for(lambda: rect() == (0, 0, *SIZE))
        time.sleep(0.3)
        float_window(browser.pid)
        wait_for(lambda: rect() == INITIAL)
        time.sleep(0.4)
        for vertical in (-1, 0, 1):
            for horizontal in (-1, 0, 1):
                if not vertical and not horizontal:
                    continue
                x, y, w, h = rect()
                right = x + w
                bottom = y + h
                sx = {-1: x + 2, 0: x + w // 2, 1: right - 2}[horizontal]
                sy = {-1: y + 2, 0: y + h // 2, 1: bottom - 2}[vertical]
                send(f"move {sx} {sy} {width} {height}")
                send("press")
                for step in (7, 18, 30):
                    tx, ty = sx + step * horizontal, sy + step * vertical
                    send(f"move {tx} {ty} {width} {height}")
                send("release")
                before = (x, y, w, h)
                try:
                    wait_for(lambda before=before: rect() != before, 2)
                except TimeoutError:
                    print("Stationary window at", before, "after dragging from", sx, sy)
                    raise
                ax, ay, aw, ah = rect()
                actual = (ax - x, ay - y, ax + aw - right, ay + ah - bottom)
                wanted = (
                    -30 if horizontal < 0 else 0,
                    -30 if vertical < 0 else 0,
                    30 if horizontal > 0 else 0,
                    30 if vertical > 0 else 0,
                )
                assert all(
                    abs(a - b) <= 2 for a, b in zip(actual, wanted, strict=True)
                ), (actual, wanted)
        close_window(browser.pid)
        assert browser.wait(timeout=10) == 0
        print("Resized the window from all four sides and corners.")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="resize-") as directory:
        run(Path(directory).resolve())
