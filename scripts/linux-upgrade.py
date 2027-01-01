"""Published Linux package -> release candidate on the same linked data folder,
with the published build still running on a second device."""

import os
import re
import runpy
import socket
import subprocess as sp
import sys
import tempfile
import time
from pathlib import Path

from release_jobs import disk
from wayland_test import (
    ROOT,
    checked,
    gecko_executable,
    continue_upgrade,
    headless_display,
    key,
    renderer_children,
    wait_for,
    windows,
)

lab = runpy.run_path(ROOT / "scripts/browser-smoke.py")
W, Window, wait = lab["WIDTH"], lab["Window"], lab["wait"]
BLUE, GECKO, GREEN, PLUM = (lab[c] for c in ("BLUE", "GECKO", "GREEN", "PLUM"))
OLD, NEW, SHOTS = map(Path, sys.argv[1:])
SHOTS.mkdir(exist_ok=True)
t0 = time.monotonic()


def say(*a):
    print(f"[{time.monotonic() - t0:5.1f}]", *a, flush=True)


def shot(name):
    sp.run(["grim", str(SHOTS / (name + ".png"))], check=False)


def run(root):
    with lab["site"]() as (base, _, _), headless_display(root, 2 * W, keyring=True) as start:
        env = {k: v for k, v in os.environ.items() if not k.startswith("MELLOW_")}
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            host = f"127.0.0.1:{s.getsockname()[1]}"
        relay, directory = OLD / "mellow-relay", root / "relay-data"
        checked(relay, "init-direct", directory, host)
        db, setup = directory / "relay.sqlite", directory / "setup-code.txt"
        start("personal", relay, "serve-direct", directory, host)
        wait_for(lambda: "listening" in (root / "personal").read_text())
        n = 0

        def keyboard():
            nonlocal n
            n += 1
            start(f"kb{n}", "wtype", "-k", "Escape", "-s", "3600000")
            time.sleep(0.25)

        def launch(kit, home):
            nonlocal n
            n += 1
            peer = start(f"b{n}", kit / "Mellow-Next", "--data", home, env=env)
            return peer

        def quit(peer, w):
            w.focus()
            key("q")
            assert peer.wait(timeout=15) == 0

        def capture(p):
            r = p.get()["rect"]
            return checked(
                "grim", "-s", "2", "-g", f"{r['x'] + r['width'] // 2 - 235},42 470x670", "-"
            )

        def read(p, mode="6", adaptive=False):
            o = ["-c", "thresholding_method=1"] if adaptive else []
            r = sp.run(
                ["tesseract", "stdin", "stdout", "--psm", mode, *o],
                input=capture(p),
                capture_output=True,
                timeout=6,
                check=True,
            )
            return " ".join(r.stdout.decode().lower().split())

        def expect(p, what):
            wait(
                what,
                lambda: any(
                    what.replace(" ", "") in read(p, m, a).replace(" ", "")
                    for m, a in (("6", False), ("6", True), ("11", False))
                ),
            )

        def enter():
            checked("wtype", "-s", "75", "-k", "Return", "-s", "140")

        def clip():
            return sp.run(
                ["wl-paste", "--no-newline"], capture_output=True, timeout=4, check=False
            ).stdout

        def paste(code):
            with sp.Popen(
                ["wl-copy", "--foreground", "--type", "text/plain;charset=utf-8"],
                stdin=sp.PIPE,
                stdout=sp.DEVNULL,
                stderr=sp.DEVNULL,
            ) as c:
                try:
                    c.stdin.write(code)
                    c.stdin.close()
                    wait("clipboard", lambda: clip() == code)
                    key("v")
                    time.sleep(0.18)
                    enter()
                finally:
                    c.terminate()

        def helpers(peer, kit):
            return sorted(
                d
                for d in ("cef", "cef-ubo")
                if (kit / d).is_dir() and renderer_children(peer, (kit / d / "mellowcef").resolve())
            )

        a, b = root / "A", root / "B"
        # --- the published build, twice, linked through the published relay
        keyboard()
        one = launch(OLD, a)
        wait("first window", lambda: len(windows(lab["APP_ID"])) == 1)
        two = launch(OLD, b)
        wait("second window", lambda: len(windows(lab["APP_ID"])) == 2)
        left, right = Window(one), Window(two)
        time.sleep(0.4)
        left.focus()
        key("l", value=">link this device")
        expect(left, "link this device")
        paste(setup.read_bytes())
        setup.unlink()
        expect(left, "start personal sync")
        enter()
        wait("first linked", lambda: (a / "paired.mellow.json").exists())
        time.sleep(0.3)
        key("l", value=">add a device")
        expect(left, "add a device")
        enter()
        expect(left, "link another device")
        code = sp.run(
            ["zbarimg", "-q", "--raw", "-"],
            input=capture(left),
            capture_output=True,
            timeout=4,
            check=True,
        ).stdout.rstrip()
        right.focus()
        key("l", value=">link this device")
        expect(right, "link this device")
        paste(code)
        expect(right, "check your relay")
        enter()
        expect(right, "verify this device")

        def digits():
            for m in ("11", "6"):
                f = re.search(r"\b([0-9]{4})\s*([0-9]{4})\b", read(right, m))
                if f:
                    return f

        d = "".join(wait_for(digits).groups()).encode()
        left.focus()
        key("l", value=">add a device")
        expect(left, "approve linux device")
        paste(d)
        expect(left, "access approved")
        right.focus()
        key("l", value=">link this device")
        wait("second linked", lambda: (b / "paired.mellow.json").exists())
        time.sleep(0.4)
        say("two published builds linked through the published relay")
        left.focus()
        checked("wtype", "-k", "Escape")
        time.sleep(0.2)
        # Chromium sign-in, Gecko sign-in, a second Space
        key("t", value=base + "/field-check?save")
        left.pixel(BLUE)
        key("l", value=base + "/field-check")
        left.pixel(GREEN)
        key("t", value=base + "/lake")
        left.title("Lake journal · Mellow Next")
        left.pixel(BLUE)
        lab["choose_engine"](True)
        left.pixel(GECKO)
        time.sleep(0.4)
        key("l", value=base + "/field-check?save")
        left.pixel(GECKO)
        time.sleep(0.6)
        left.pixel(GECKO)
        key("l", value=base + "/field-check")
        left.pixel(GREEN)
        key("n", shift=True, value="Trails")
        time.sleep(0.5)
        key("t", value=base + "/ridge")
        left.title("Marble Ridge · Mellow Next")
        left.pixel(PLUM)
        time.sleep(0.6)
        shot("1-published")
        say(
            "published build: Chromium",
            helpers(one, OLD),
            "signed in, Gecko signed in, Space Trails with a tab",
        )
        paired = (a / "paired.mellow.json").read_bytes()
        stores = lambda: sorted(
            {p.name for p in a.rglob("*") if p.is_dir() and p.parent.parent.name == "sites"}
        )
        say("profile folders", stores())
        quit(one, left)
        # --- the release candidate on that folder. The published one stays open
        keyboard()
        one = launch(NEW, a)
        wait("new window", lambda: len(windows(lab["APP_ID"])) == 2)
        left = Window(one)
        time.sleep(0.8)
        left.focus()
        shot("2-new-start")
        continue_upgrade(a)
        left.title("Marble Ridge · Mellow Next")
        key("1")
        left.pixel(PLUM)
        shot("2b-space")
        say("new build: Space Trails and its tab are there")
        key("Page_Up", shift=True)
        time.sleep(0.5)

        key("1")
        left.pixel(GREEN)
        g1 = helpers(one, NEW)
        shot("3-chromium")
        say("first tab opens signed in; Chromium helper", g1)
        assert len(g1) == 1
        key("2")
        time.sleep(0.3)
        left.pixel(GREEN)
        shot("4-gecko")
        kids = renderer_children(one, gecko_executable(NEW / "gecko/firefox").resolve())
        say("second tab opens signed in; Gecko running", bool(kids))
        assert kids
        assert (a / "paired.mellow.json").read_bytes() == paired
        say(
            "device link file unchanged; profile folders",
            stores(),
            [p.read_text().strip() for p in a.rglob("chromium.choice")],
        )
        # sync in both directions between the published build and the new one
        key("t", value=base + "/lake")
        left.title("Lake journal · Mellow Next")
        time.sleep(0.5)
        right.focus()
        checked("wtype", "-k", "Escape")
        time.sleep(0.3)
        key("3")
        right.title("Lake journal · Mellow Next")
        say("a tab opened in the new build opens in the published build")
        key("t", value=base + "/ridge")
        right.title("Marble Ridge · Mellow Next")
        time.sleep(0.6)
        left.focus()
        key("4")
        left.title("Marble Ridge · Mellow Next")
        say("a tab opened in the published build opens in the new build")
        key("w")
        time.sleep(0.8)
        right.focus()
        shot("5-both")
        assert "Marble Ridge" not in right.get()["name"]
        say("closing it in the new build closes it in the published build")
        active = checked(relay, "devices", db).count(b"Active")
        say("relay: active devices", active)
        assert active == 2
        # restart once more, and update the second device as well
        quit(one, left)
        quit(two, right)
        keyboard()
        one = launch(NEW, a)
        wait("window", lambda: len(windows(lab["APP_ID"])) == 1)
        two = launch(NEW, b)
        wait("windows", lambda: len(windows(lab["APP_ID"])) == 2)
        left, right = Window(one), Window(two)
        time.sleep(0.8)
        left.focus()
        key("1")
        left.pixel(GREEN)
        key("2")
        time.sleep(0.3)
        left.pixel(GREEN)
        say("second start of the new build: both sign-ins still there")
        key("t", value=base + "/ridge")
        left.title("Marble Ridge · Mellow Next")
        time.sleep(0.6)
        right.focus()
        key("4")
        right.title("Marble Ridge · Mellow Next")
        say("both devices updated: still in sync")
        for p, w in ((one, left), (two, right)):
            quit(p, w)


with tempfile.TemporaryDirectory(dir=disk(), prefix="mu-") as work:
    run(Path(work))
print("Upgrade passed.")
