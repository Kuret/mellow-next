#!/usr/bin/env python3
"""Exercise the interactive site launcher without touching a host display."""

import subprocess as sp
import tempfile
import time
from io import BytesIO
from pathlib import Path

from PIL import Image
from wayland_test import ROOT, checked, has_pointer, headless_display, wait_for

WIDTH, HEIGHT = 1820, 960
COMMAND = ROOT / "scripts/ladybird-window.sh"
POINTER = ROOT / "target/debug/examples/smoke-pointer"


def sample(site):
    site.mkdir()
    (site / "index.html").write_text("""
        <!doctype html><meta charset="utf-8"><title>Control check</title>
        <link rel=stylesheet href="/theme.css">
        <button id="a">Pick a stop</button><script src="./logic.js"></script>
    """)
    (site / "theme.css").write_text("""
        body {background: #0878b3}
        @media (max-width: 380px) { body {background: #4b3573} }
        button {position: absolute; inset: 50px 50px auto; height: 200px; background: white}
    """)
    (site / "logic.js").write_text("""
        const target = document.querySelector('#a')
        const show = value => document.body.style.background = value
        let picks = 0
        target.addEventListener('pointerenter', () => show('#5544cc'))
        target.addEventListener('pointerleave', () => show('#0878b3'))
        target.addEventListener('click', () => show(++picks === 1 ? '#13ab6c' : '#c02c2c'))
    """)


def matches(image, color, panes):
    return all(bytes(image.getpixel((x, 389))[:3]).hex() == color for x in panes)


def interactive(work, site):
    with headless_display(work, WIDTH, HEIGHT) as start:
        pointer = start("pointer", POINTER, work, stdin=sp.PIPE)
        wait_for(has_pointer)
        browser = start("sample", COMMAND, "--site", site)

        def send(action):
            pointer.stdin.write((action + "\n").encode())
            pointer.stdin.flush()
            time.sleep(0.1)

        def check(color):
            def each_pane():
                if browser.poll() is not None:
                    raise RuntimeError((work / "sample").read_text()[-800:])
                with Image.open(BytesIO(checked("grim", "-"))) as image:
                    return matches(image, color, [350, 765, 1150, 1590])

            wait_for(each_pane, seconds=45)

        check("0878b3")
        # Give all engines time to install the page listeners.
        time.sleep(0.6)
        send(f"move 1610 120 {WIDTH} {HEIGHT}")
        check("5544cc")
        send("press")
        send("release")
        check("13ab6c")
        time.sleep(0.4)
        check("13ab6c")
        # The outer compositor and its nested Wayland client both have
        # to bind the new keyboard before the keystroke.
        checked("wtype", "-s", "450", "-k", "Escape", "-s", "300")
        if browser.wait(timeout=15):
            raise RuntimeError("The comparison did not close cleanly.")


def capture(work, site, zoom, expected):
    path = work / f"two engines {zoom}.png"
    sp.run(
        [
            COMMAND,
            "--site",
            site,
            "--engines",
            "Gecko",
            "Ladybird",
            "--save",
            path,
            "--zoom",
            str(zoom),
            "--width",
            "1152",
            "--height",
            "768",
        ],
        check=True,
        timeout=90,
    )
    with Image.open(path) as image:
        if image.size != (1152, 768) or not matches(image, expected, [370, 950]):
            raise RuntimeError("Expected the test page in both panes.")


def main():
    sp.run(
        [
            "cargo",
            "build",
            "--locked",
            "-p",
            "mellow-wayland",
            "--example",
            "smoke-pointer",
        ],
        cwd=ROOT,
        check=True,
    )
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        site = root / "example site"
        sample(site)
        capture(root, site, 100, "0878b3")
        capture(root, site, 125, "4b3573")
        interactive(root, site)
        print(
            "Gecko and Ladybird saved a comparison. All four engines followed the hover and click."
        )


if __name__ == "__main__":
    main()
