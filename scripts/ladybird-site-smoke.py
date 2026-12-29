#!/usr/bin/env python3
"""Exercise the interactive site launcher without touching a host display."""

import argparse
import subprocess as sp
import tempfile
import time
from io import BytesIO
from pathlib import Path

from PIL import Image
from wayland_test import ROOT, checked, has_pointer, headless_display, wait_for

WIDTH, HEIGHT = 1820, 960
POINTER = ROOT / "target/debug/examples/smoke-pointer"


def sample(site):
    site.mkdir()
    (site / "index.html").write_text("""
        <!doctype html><meta charset="utf-8"><title>Control check</title>
        <link rel=stylesheet href="/theme.css">
        <button id="a">Pick a stop</button><script src="/logic.js"></script>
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
        if (location.pathname === '/walks/ridge') {
            show('#826612')
        } else {
            target.addEventListener('pointerenter', () => show('#5544cc'))
            target.addEventListener('pointerleave', () => show('#0878b3'))
            target.addEventListener('click', () => {
                if (location.pathname === '/') {
                    location.href = '/walks/ridge'
                } else if (++picks === 1) {
                    history.pushState({}, '', '/walks/reed?via=click#east')
                    show('#13ab6c')
                } else {
                    location.href = '/views/'
                }
            })
        }
    """)
    (site / "views").mkdir()
    (site / "views" / "index.html").write_text("""
        <!doctype html><meta charset="utf-8"><title>Walking routes</title>
        <link rel=stylesheet href="/theme.css">
        <body style="background:#c02c2c">
        <button id="a">Confirm</button><script>
        document.querySelector('#a').onclick = () => {
            if (location.pathname === '/selected') {
                document.body.style.background = '#086c4e'
            } else {
                history.replaceState({}, '', '/selected')
                document.body.style.background = '#4754cd'
            }
        }
        </script>
    """)


def matches(image, color, panes):
    return all(bytes(image.getpixel((x, 389))[:3]).hex() == color for x in panes)


def controls(send, check):
    def background(value):
        check(lambda image: matches(image, value, [350, 765, 1150, 1590]))

    background("0878b3")
    # Give all engines time to install the page listeners.
    time.sleep(0.6)
    send(f"move 1610 120 {WIDTH} {HEIGHT}")
    background("5544cc")
    send("press")
    send("release")
    background("13ab6c")
    time.sleep(0.6)
    background("13ab6c")
    send("press")
    send("release")
    background("c02c2c")
    time.sleep(0.6)
    send("press")
    send("release")
    background("4754cd")
    time.sleep(0.6)
    send("press")
    send("release")
    background("086c4e")


def routes(send, check):
    panes = [350, 765, 1150, 1590]
    check(lambda image: matches(image, "0878b3", panes))
    time.sleep(0.6)
    send(f"move 1610 120 {WIDTH} {HEIGHT}")
    check(lambda image: matches(image, "5544cc", panes))
    send("press")
    send("release")
    check(lambda image: matches(image, "826612", panes))


def guide(send, check):
    # The paragraph in the guide wraps differently in each engine.
    # Check the final marker in each list, independent of its text position.
    edges = [232, 628, 1024, 1420]
    green = bytes.fromhex("20594b")

    def buttons(x, color):
        check(
            lambda image: all(
                bytes(image.getpixel((left + x, 336))[:3]) == color for left in edges
            )
        )

    def last_stop(image, left):
        region = image.crop((left + 22, 500, left + 38, 815))
        return region.convert("RGB").tobytes().count(green) >= 16

    buttons(52, green)
    time.sleep(0.5)
    send(f"move 1700 340 {WIDTH} {HEIGHT}")
    buttons(229, bytes.fromhex("ffffff"))
    send("press")
    send("release")
    buttons(229, green)
    check(lambda image: not any(last_stop(image, left) for left in edges))
    send(f"move 1570 622 {WIDTH} {HEIGHT}")
    send("wheel 8")
    check(lambda image: all(last_stop(image, left) for left in edges))
    send("wheel -8")
    check(lambda image: not any(last_stop(image, left) for left in edges))


def local_keys(root, command):
    # A real linked click must stop before any field is focused. After
    # separation only the selected site pane can accept ordinary keys.
    site = root / "fields"
    site.mkdir()
    (site / "index.html").write_text("""
        <!doctype html><meta charset="utf-8"><title>Find a trail</title>
        <style>
          body { background:#183460 }
          input { position:absolute; inset:50px 50px auto; height:130px }
          input[type=password] { top:230px }
        </style>
        <input aria-label="Trail">
        <input type="password" aria-label="Test password">
        <script>
          const [trail, secret] = document.querySelectorAll('input')
          const show = value => document.body.style.background = value
          trail.oninput = () => show(trail.value === 'rock' ? '#098755' : '#c02c2c')
          secret.onfocus = () => show('#87571a')
          secret.oninput = () => show('#ef002a')
          document.onkeydown = e => {
            if (e.key.length === 1 && e.target !== trail) show('#ef002a')
          }
        </script>
    """)
    work = root / "keys"
    work.mkdir()

    def exercise(send, check):
        def tap(x, y):
            send(f"move {x} {y} {WIDTH} {HEIGHT}")
            send("press")
            send("release")
            time.sleep(0.35)

        def type_word():
            checked(ROOT / "target/debug/examples/smoke-keys", work)
            time.sleep(0.25)

        def verify(color):
            check(
                lambda im: matches(im, "183460", [350, 765, 1150])
                and matches(im, color, [1590])
            )

        verify("183460")
        time.sleep(0.6)
        tap(1602, 128)
        # GPUI dims the panes while waiting for an explicit decision.
        check(lambda im: matches(im, "18315b", [350, 765, 1150, 1590]))
        type_word()
        tap(85, 494)  # Use separately
        verify("183460")
        tap(1602, 128)
        type_word()
        verify("098755")
        tap(1602, 288)
        verify("87571a")
        type_word()
        verify("87571a")
        send(f"move 401 123 {WIDTH} {HEIGHT}")
        checked("wtype", "-s", "450", "-k", "Escape", "-s", "400")
        tap(480, 256)  # Discard test data

    interactive(work, exercise, command, "--site", site, edited=True)


def interactive(work, exercise, *command, edited=False):
    with headless_display(work, WIDTH, HEIGHT) as start:
        pointer = start("pointer", POINTER, work, stdin=sp.PIPE)
        wait_for(has_pointer)
        browser = start("sample", *command)

        def send(action):
            pointer.stdin.write((action + "\n").encode())
            pointer.stdin.flush()
            time.sleep(0.1)

        def check(predicate):
            def each_pane():
                if browser.poll() is not None:
                    raise RuntimeError((work / "sample").read_text()[-800:])
                with Image.open(BytesIO(checked("grim", "-"))) as image:
                    return predicate(image)

            wait_for(each_pane, seconds=45)

        exercise(send, check)
        # The outer compositor and its nested Wayland client both have
        # to bind the new keyboard before the keystroke.
        if not edited:
            checked("wtype", "-s", "450", "-k", "Escape", "-s", "300")
        if browser.wait(timeout=15):
            raise RuntimeError("The comparison did not close cleanly.")


def capture(work, site, command, zoom, expected):
    path = work / f"two engines {zoom}.png"
    sp.run(
        [
            command,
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
    parser = argparse.ArgumentParser(description=__doc__)
    version = parser.add_mutually_exclusive_group()
    version.add_argument(
        "--native-guide",
        type=Path,
        help="path to the desktop built with ladybird-guide",
    )
    version.add_argument(
        "--kit", type=Path, help="directory of the extracted Mellow-Ladybird lab"
    )
    args = parser.parse_args()
    if args.native_guide:
        with tempfile.TemporaryDirectory() as work:
            interactive(
                Path(work),
                guide,
                args.native_guide.resolve(),
                "--compare-guide",
                "Ladybird,Chromium,Gecko,WebKit",
                "100",
            )
        print("The guide switched walks and scrolled both ways in all four panes.")
        return
    command = (
        args.kit.resolve() / "Mellow-Ladybird"
        if args.kit
        else ROOT / "scripts/ladybird-window.sh"
    )
    sp.run(
        [
            "cargo",
            "build",
            "--locked",
            "-p",
            "mellow-wayland",
            "--example",
            "smoke-pointer",
            "--example",
            "smoke-keys",
        ],
        cwd=ROOT,
        check=True,
    )
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        site = root / "example site"
        sample(site)
        capture(root, site, command, 100, "0878b3")
        capture(root, site, command, 125, "4b3573")
        interactive(root, controls, command, "--site", site)
        local_keys(root, command)
        route_test = root / "router"
        route_test.mkdir()
        interactive(route_test, routes, command, "--site", site, "--spa")
        if args.kit:
            trial = root / "guide"
            trial.mkdir()
            interactive(trial, guide, command, "--site", args.kit.resolve() / "example")
            print("The guide switched walks and scrolled both ways in all four panes.")
        print(
            "Gecko and Ladybird saved a comparison. All four engines followed links and app routes."
        )


if __name__ == "__main__":
    main()
