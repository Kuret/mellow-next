"""Published Windows ZIP, then the candidate, on the same data folder under Wine."""

import os
import runpy
import shutil
import socket
import sqlite3
import sys
import tempfile
import time
from pathlib import Path
from zipfile import ZipFile

from PIL import ImageGrab
from release_jobs import disk
from wayland_test import ROOT, checked, headless_display, wait_for
from webgl_test import matches
from x11_test import locate, start_x

ui = runpy.run_path(ROOT / "scripts/windows-ui.py")
lab = runpy.run_path(ROOT / "scripts/browser-smoke.py")
OLD, NEW, RELAY = map(Path, sys.argv[1:4])
SHOT = Path(sys.argv[4])
t0 = time.monotonic()


def say(*a):
    print(f"[{time.monotonic() - t0:5.0f}]", *a, flush=True)


def unpack(archive, folder):
    if folder.exists():
        shutil.rmtree(folder)
    folder.mkdir(parents=True)
    with ZipFile(archive) as z:
        z.extractall(folder, [n for n in z.namelist() if not n.startswith("ladybird/")])


class App:
    def __init__(self, start, env, data, name):
        self.p, self.closed = ui["browser_process"](start, env, ["--data", data], name)

        def alive():
            if self.p.poll() is not None:
                raise RuntimeError("The Windows app exited.")

        self.win, self.left, self.top, self.w, self.h = locate(alive)
        time.sleep(0.6)

    def key(self, c, n=1):
        for _ in range(n):
            checked("xdotool", "key", "--clearmodifiers", c)
            time.sleep(0.25)

    def continue_upgrade(self, home):
        # The old test profiles contain the extension, but no personal rules.
        answer = home / "ublock-origin-note"
        assert not answer.exists()
        self.key("Right")
        self.key("Return")
        wait_for(answer.is_file, 10)

    def enter(self, combo, text):
        self.key(combo)
        checked("xdotool", "type", "--delay", "18", text)
        self.key("Return")

    def title(self):
        return checked("xdotool", "getwindowname", self.win).decode().strip()

    def color(self, name, seconds=35):
        want = tuple(bytes.fromhex(lab[name]))
        try:
            wait_for(
                lambda: matches(
                    ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).getpixel(
                        (self.left + round(self.w * 0.6), self.top + round(self.h * 0.5))
                    ),
                    want,
                ),
                seconds,
            )
        except TimeoutError:
            ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).save(SHOT)
            raise AssertionError(f"Expected {name}, title {self.title()!r}")

    def named(self, text):
        wait_for(lambda: self.title() == text, 25)

    def engine(self, i):
        self.key("ctrl+e")
        self.key("Down", i)
        self.key("Return")

    def quit(self):
        self.key("alt+F4")
        self.closed(20)


def signed_in(app, base, color):
    app.enter("ctrl+t", base + "/field-check?save")
    app.color(color)
    app.enter("ctrl+l", base + "/field-check")
    app.color("GREEN")


with tempfile.TemporaryDirectory(dir=disk(), prefix="mw-") as work:
    root = Path(work).resolve()
    (root / "home").mkdir(mode=0o700)
    with headless_display(root, 1440, 918) as start, lab["site"]() as (base, _, _):
        start_x(root, start, None, 1440, 918)
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            host = f"127.0.0.1:{s.getsockname()[1]}"
        checked(RELAY, "init-direct", root / "relay", host)
        code = (root / "relay/setup-code.txt").read_text().strip()
        start("personal", RELAY, "serve-direct", root / "relay", host)

        def ops():
            db = sqlite3.connect(f"file:{root / 'relay/relay.sqlite'}?mode=ro", uri=True)
            n = {
                t: db.execute(f'select count(*) from "{t}"').fetchone()[0]
                for (t,) in db.execute("select name from sqlite_master where type='table'")
            }
            db.close()
            return sum(n.values())

        with ui["prepare"](None, NEW, root, 1) as env:
            env.update(MELLOW_ACCELERATED="")
            c = root / "wine/drive_c"
            folder = c / "Mellow"
            unpack(OLD, folder)
            a = App(start, env, r"C:\One", "old1")
            a.enter("ctrl+l", "> link this device")
            time.sleep(1)
            checked("xdotool", "type", "--delay", "6", code)
            a.key("Return")
            time.sleep(5)
            a.key("Return")
            try:
                wait_for(lambda: list((c / "One").rglob("paired.mellow.json")), 40)
            except TimeoutError:
                ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).save(SHOT)
                raise
            time.sleep(1)
            say("published ZIP: linked to the published relay")
            signed_in(a, base, "BLUE")
            a.enter("ctrl+t", base + "/lake")
            a.color("BLUE")
            a.engine(2)
            a.color("GECKO")
            a.enter("ctrl+l", base + "/field-check?save")
            a.color("GECKO")
            time.sleep(1)
            a.enter("ctrl+l", base + "/field-check")
            a.color("GREEN")
            a.enter("ctrl+shift+n", "Trails")
            a.named("Mellow Next")
            a.enter("ctrl+t", base + "/ridge")
            a.named("Marble Ridge · Mellow Next")
            a.color("PLUM")
            time.sleep(1)
            a.quit()
            stores = lambda d: sorted(
                {
                    p.name
                    for p in (c / d).rglob("*")
                    if p.is_dir() and p.parent.parent.name == "sites"
                }
            )
            pair = next((c / "One").rglob("paired.mellow.json")).read_bytes()
            say(
                "published ZIP: Chromium and Gecko signed in, Space Trails with a tab; profiles",
                stores("One"),
            )
            b = App(start, env, r"C:\Two", "old2")
            b.enter("ctrl+t", base + "/field-check")
            b.color("PLUM")
            b.engine(4)
            time.sleep(1)
            b.color("PLUM")
            b.enter("ctrl+l", base + "/field-check?save")
            b.color("BLUE")
            b.quit()
            say(
                "published ZIP, second folder: signed in with Chromium and uBlock Origin; profiles",
                stores("Two"),
            )
            b = App(start, env, r"C:\Two", "old3")
            signed_in(b, base, "BLUE")
            b.quit()
            say("Stock Chromium was used last and kept a separate sign-in.; profiles", stores("Two"))
            d = App(start, env, r"C:\Three", "old4")
            d.enter("ctrl+t", base + "/field-check")
            d.color("PLUM")
            d.engine(4)
            time.sleep(1)
            d.color("PLUM")
            d.enter("ctrl+l", base + "/field-check?save")
            d.color("BLUE")
            time.sleep(1)
            d.quit()
            say("published ZIP, third folder: uBlock Origin was used last; profiles", stores("Three"))
            unpack(NEW, folder)
            before = ops()
            a = App(start, env, r"C:\One", "new1")
            a.named("Marble Ridge · Mellow Next")
            a.continue_upgrade(c / "One")
            a.key("ctrl+1")
            a.color("PLUM")
            say("candidate: Space Trails and its tab are there")
            a.key("ctrl+shift+Prior")
            time.sleep(1)
            a.key("ctrl+1")
            a.color("GREEN")
            say("candidate: the Chromium tab is signed in")
            a.key("ctrl+2")
            time.sleep(0.5)
            a.color("GREEN")
            say("candidate: the Gecko tab is signed in")
            a.enter("ctrl+t", base + "/lake")
            a.named("Lake journal · Mellow Next")
            wait_for(lambda: ops() > before, 20)
            assert next((c / "One").rglob("paired.mellow.json")).read_bytes() == pair
            say(
                "candidate: still linked, a new tab reached the relay; profiles",
                stores("One"),
                [p.read_text().strip() for p in (c / "One").rglob("chromium.choice")],
            )
            a.quit()
            a = App(start, env, r"C:\One", "new2")
            a.key("ctrl+1")
            a.color("GREEN")
            a.key("ctrl+2")
            time.sleep(0.5)
            a.color("GREEN")
            a.quit()
            say("candidate, second start: both still signed in")
            b = App(start, env, r"C:\Two", "new3")
            b.continue_upgrade(c / "Two")
            b.enter("ctrl+t", base + "/field-check")
            b.color("GREEN")
            say(
                "candidate, folder with both: signed in, from",
                [p.read_text().strip() for p in (c / "Two").rglob("chromium.choice")],
                "profiles",
                stores("Two"),
            )
            b.quit()

            def still_there(data, name, *, patched=False, first_upgrade=False):
                """Every kind of site data of an earlier build, not only the cookie."""
                app = App(start, env, data, name)
                if first_upgrade:
                    app.continue_upgrade(c / "Three")
                app.enter("ctrl+t", base + "/field-check")
                if patched:
                    app.color("PLUM")
                    app.engine(4)
                app.color("GREEN")
                app.quit()

            for launch in (1, 2):
                still_there(r"C:\Three", f"new4-{launch}", first_upgrade=launch == 1)
            say("candidate: all site data of the patched Chromium is there; profiles", stores("Three"))
            unpack(OLD, folder)
            still_there(r"C:\One", "back1")
            still_there(r"C:\Three", "back3", patched=True)
            say("published ZIP again: it still finds the site data of both engines")
            unpack(NEW, folder)
            still_there(r"C:\One", "again1")
            still_there(r"C:\Three", "again3")
            say("candidate again: the site data is still there")
print("Upgrade passed.")
