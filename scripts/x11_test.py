"""Real GPUI window checks on a private X display."""

import os
import runpy
import secrets
import subprocess as sp
import time
from collections import Counter
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from threading import Event, Thread

from PIL import ImageGrab
from wayland_test import ROOT, checked, site_owners, wait_for
from webgl_test import matches, site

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


def start_x(root, start, gpu, width, height):
    # No client should be able to connect without this run’s cookie.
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
    manager = start("openbox", "openbox", "--sm-disable")

    def managing():
        # Openbox claims the root before it is ready to map a new window.
        if manager.poll() is not None:
            raise RuntimeError("The test window manager stopped.")
        return b"_NET_CLIENT_LIST(WINDOW)" in checked(
            "xprop", "-root", "_NET_CLIENT_LIST"
        )

    wait_for(managing)


def locate(alive):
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

    window = wait_for(find, 30)
    checked("xdotool", "windowactivate", "--sync", window)
    time.sleep(0.5)
    return window, *client_rect(window)


def client_rect(window):
    # Some xdotool versions count Openbox's frame offset twice. xwininfo
    # translates the client origin directly to root coordinates.
    info = checked("env", "LC_ALL=C", "xwininfo", "-id", window).decode(
        errors="replace"
    )
    values = {}
    for line in info.splitlines():
        key, sep, value = line.strip().partition(":")
        if sep and key in (
            "Absolute upper-left X",
            "Absolute upper-left Y",
            "Width",
            "Height",
        ):
            values[key] = int(value.strip())
    return (
        values["Absolute upper-left X"],
        values["Absolute upper-left Y"],
        values["Width"],
        values["Height"],
    )


def check_wheel(key, left, top, width, height, window, snapshot, pixel):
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
                    print(checked("xdotool", "getwindowname", window).decode().strip())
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
            print(f"{engine} scrolled the page and a nested region in both directions.")


def check_fullscreen(engine, key, window, left, top, width, height, scale, snapshot):
    checks = runpy.run_path(ROOT / "scripts/browser-smoke.py")
    screen = snapshot().size
    size = (width, height)
    assert screen[0] > width and screen[1] > height
    pink, teal, purple = ("f01e72", "12d4e5", checks["PLUM"])

    def enter(shortcut, value):
        key(shortcut)
        checked("xdotool", "type", "--delay", "19", value)
        key("Return")

    def click(x, y):
        checked(
            "xdotool",
            "mousemove",
            str(round(x)),
            str(round(y)),
            "sleep",
            "0.12",
            "click",
            "1",
        )

    def dimensions():
        geometry = dict(
            line.split("=", 1)
            for line in checked("xdotool", "getwindowgeometry", "--shell", window)
            .decode()
            .splitlines()
        )
        return int(geometry["WIDTH"]), int(geometry["HEIGHT"])

    def color(image, point, value):
        rgb = image.getpixel(tuple(map(round, point)))
        return all(
            abs(a - b) <= 7 for a, b in zip(rgb, bytes.fromhex(value), strict=True)
        )

    def restored():
        wait_for(lambda: dimensions() == size)
        wait_for(
            lambda: color(snapshot(), (left + 390 * scale, top + height / 3), teal)
        )
        wait_for(
            lambda: color(
                snapshot(), (left + width - 80 * scale, top + height / 2), purple
            )
        )

    def toolbox():
        # A live inspector has icons and text where the bottom of the
        # solid-color video used to be. Allow for both Firefox themes.
        corner = (left + 264 * scale, top + height * 0.53)
        opposite = (left + 450 * scale, top + height - 37 * scale)
        strip = snapshot().crop(tuple(map(round, (*corner, *opposite))))
        return strip.getcolors(maxcolors=35) is None

    def movie():
        wait_for(lambda: dimensions() == screen)
        for value in (pink, teal):

            def both_edges(value=value):
                image = snapshot()
                return all(
                    color(image, (x, y), value)
                    for x in (32, screen[0] - 32)
                    for y in (screen[1] / 2, screen[1] - 65)
                )

            wait_for(both_edges, 15)

    finish_video_frame = Event()
    with (
        checks["movie_site"](finish_video_frame=finish_video_frame) as (
            base,
            visits,
            requests,
        ),
        ExitStack() as stack,
    ):
        stack.callback(finish_video_frame.set)
        if engine == "Gecko":
            enter("ctrl+t", "> default engine")
            key("Down")
            key("Down")
            key("Return")
        enter("ctrl+t", base + "/ridge")
        center = (left + width / 2, top + height / 2)
        wait_for(lambda: color(snapshot(), center, purple), 25)
        enter("ctrl+t", base + "/lookout")
        wait_for(lambda: color(snapshot(), center, teal), 25)
        enter("ctrl+shift+s", "ridge")
        restored()
        exits = ["Escape", None]
        if engine == "Gecko":
            key("F12")
            wait_for(toolbox, 15)
            exits.append("F12")
        for shortcut in exits:
            click(left + 390 * scale, top + height / 3)
            movie()
            if shortcut == "Escape":
                key("b")
                wait_for(lambda: requests["/fullscreen-frame/started"], 15)
                movie()
                assert not requests["fullscreen-frame-timeout"], requests
            elif shortcut is None:
                # The same load stays pending across Escape and re-entry.
                assert not requests["fullscreen-frame-timeout"], requests
                finish_video_frame.set()
                wait_for(lambda: requests["/fullscreen-frame/loaded"], 15)
            if shortcut:
                key(shortcut)
            else:
                click(screen[0] / 2, screen[1] / 2)
            restored()
            if engine == "Gecko":
                wait_for(toolbox, 15)
        key("F11")
        wait_for(lambda: dimensions() == screen)
        wait_for(
            lambda: color(snapshot(), (screen[0] - 80 * scale, screen[1] / 2), purple)
        )
        click(390 * scale, screen[1] / 3)
        movie()
        key("Escape")
        wait_for(
            lambda: color(snapshot(), (screen[0] - 80 * scale, screen[1] / 2), purple)
        )
        assert dimensions() == screen
        key("F11")
        restored()
        assert visits == {"/lookout": 1, "/ridge": 1}, visits
        key("ctrl+r")
        wait_for(lambda: b"Balcony" in checked("xdotool", "getwindowname", window), 20)
        # The previous player can still be on screen when the new title
        # arrives. Check for moving video in the embedded player before
        # sending the one click that must take it full screen.
        restored()
        point = (left + 390 * scale, top + height / 3)
        wait_for(lambda: color(snapshot(), point, pink))
        wait_for(lambda: color(snapshot(), point, teal))
        click(left + 390 * scale, top + height / 3)
        movie()
        key("Escape")
        restored()
        assert visits == {"/lookout": 2, "/ridge": 1}, visits
        print(
            f"{engine} video filled the display. Escape and the page control restored the split. With F11 already on, the window stayed full screen."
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

    def marked(pane, x, y):
        image = ImageGrab.grab(xdisplay=os.environ["DISPLAY"])
        cx = round(left + scale * (232 + pane * (w + 6) + x * w))
        cy = round(top + scale * (7 + y * h))

        def orange(dx, dy):
            return any(
                matches(
                    image.getpixel((cx + dx * radius, cy + dy * radius)),
                    (255, 162, 66),
                )
                for radius in range(round(10 * scale), round(16 * scale) + 1)
            )

        return all(orange(*axis) for axis in ((1, 0), (0, 1), (-1, 0), (0, -1)))

    def highlighted_action(contrast=15):
        # Font metrics change the height of the warning. Locate the
        # highlighted 34 px action underneath it. Sample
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
            run = run + 1 if shade - background >= contrast else 0
            if run == 28:
                return y - 11

    def click():
        checked("xdotool", "click", "1")
        time.sleep(0.12)

    def choose(n):
        for _ in range(n):
            key("Down")
        key("Return")

    with checks["site"](comparison_sessions=True) as (base, visits, _):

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

            # A comparison only follows until the user confirms this.
            key("ctrl+shift+k")
            choose(1)
            time.sleep(0.25)
            key("ctrl+shift+y")
            key("Escape")
            key("ctrl+shift+y")
            point(0, 0.41, 0.15)
            click()
            both("sample-insert")
            for i in range(2):
                assert visits[f"/observe/{i}/sample-before"] == 1
                assert visits[f"/observe/{i}/sample-insert"] == 1
                assert not visits[f"/observe/{i}/sample-click"]
                assert not visits[f"/observe/{i}/sample-focus"]
                assert not visits[f"/observe/{i}/unexpected"]

            def highlights(follower):
                image = ImageGrab.grab(xdisplay=os.environ["DISPLAY"])

                def color(pane, x, y):
                    return image.getpixel((
                        round(left + scale * (232 + pane * (w + 6) + x * w)),
                        round(top + scale * (7 + y * h)),
                    ))

                return (
                    matches(color(follower, 0.75, 0.05), (55, 55, 55))
                    and matches(color(follower, 0.19, 0.15), (255, 162, 66))
                    and matches(color(1 - follower, 0.75, 0.05), (20, 112, 208))
                )

            key("ctrl+d")
            wait_for(lambda: highlights(1))
            point(0, 0.19, 0.15)
            click()
            key("space")
            wait_page()
            key("ctrl+2")
            key("space")
            wait_for(lambda: highlights(0))
            move(110, 67)
            assert not any(path.endswith(("/hover", "/click")) for path in visits)
            key("Escape")
            wait_page()
            print("Pixel inspection highlighted the moved button without clicking it.")
            for dimensions in ("390/844", "844/390", "768/1024", "1280/800", "1440/900"):
                key("ctrl+shift+m")
                both("viewport/" + dimensions)
                time.sleep(0.25)
            key("ctrl+shift+m")
            wait_page()
            time.sleep(0.4)
            assert visits["/compare"] == 3
            print("Both engines matched all five fixed sizes without reloading.")
            point(0, 0.19, 0.15)
            both("hover")
            click()
            both("click")
            # Wine's top-level window includes resize borders. Measure the
            # renderer viewport itself while the page is still at 100%.
            before = wait_for(lambda: next((
                tuple(map(int, path.split("/")[-2:]))
                for path in visits.copy()
                if path.startswith("/observe/0/clicked-at/")
            ), None))
            move(232 + 6 + 1.5 * w, 7 + h + 13)
            for _ in range(3):
                key("ctrl+equal")
            # Gecko quantizes the composition of display and page zoom
            # to whole app units. At 1.25x this can change the CSS extent.
            tolerance = max(2, round(max(before) * 0.015)) if scale == 1.25 else 2
            sizes = wait_for(
                lambda: checks["at_comparison_zoom"](visits, 2, *before, tolerance)
            )
            print("CSS viewports at 125% zoom", sizes)
            time.sleep(0.3)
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
            # Only the leading page gets the click. The pair stays linked.
            point(1, 0.52, 0.9)
            click()
            wait_for(lambda: visits["/observe/1/wrong"] == 1)
            move(110, 67)
            wait_for(lambda: marked(1, 0.52, 0.9))
            assert not marked(0, 0.52, 0.9)
            assert not visits["/observe/0/wrong"]
            # A password field pauses the pair before the click.
            point(1, 0.23, 0.9)
            click()
            move(95, wait_for(highlighted_action))
            assert not any("typed" in path for path in visits)
            click()
            point(1, 0.23, 0.9)
            click()
            checked("xdotool", "type", "--delay", "25", "x")
            wait_for(lambda: visits["/observe/1/typed"] == 1)
            time.sleep(0.3)
            assert not visits["/observe/0/typed"] and not visits["/observe/0/wrong"]
            # Return to start sits below the three ways to use the panes. The
            # first of those is the one in use. Each engine keeps its login.
            move(95, wait_for(highlighted_action) + 3 * 39)
            click()
            choose(1)
            both("signed-in")
            assert visits["/compare"] == 5
            wait_page()
            time.sleep(0.35)
            move(95, wait_for(highlighted_action) + 2 * 39)
            click()
            point(1, 0.63, 0.15)
            click()
            wait_for(lambda: all(visits[f"/observe/{i}/click"] == 2 for i in [0, 1]))
            key("ctrl+w")
            choose(1)
            # Chromium keeps a zoom level per site in the profile, so the
            # comparison at 125% zoomed the hidden tab along. It has to come
            # back at 100%. The page then hears of its own size once.
            full = (width / scale - 232 - 7, height / scale - 14)

            def restored():
                sizes = (
                    tuple(map(int, path.split("/")[-2:]))
                    for path in visits.copy()
                    if path.startswith("/observe/0/viewport/")
                )
                return any(
                    abs(a - b) <= 16 and abs(c - d) <= 16
                    for a, c in sizes
                    for b, d in [full]
                )

            wait_for(lambda: read_title() == b"Resized \xc2\xb7 Mellow Next" and restored())
            title = read_title()
            previous = visits.copy()
            key("ctrl+e")
            choose(5)
            choose(1)
            wait_for(lambda: read_title().startswith(b"Compare engines"), 12)
            checks["check_shared_site_data"](visits, previous)
            key("ctrl+w")
            wait_for(lambda: read_title() == title)
            print(
                "Compared Chromium and Gecko through a hover, click, drag, scroll, mismatch and independent input."
            )
        except Exception:
            print("Window size", width, height, "title", read_title(), "events", visits)
            raise


FIELD = b"""<!doctype html><meta charset=utf-8><title>Loading</title>
<style>body{margin:0;background:#274d3d}input,select{position:fixed;left:30%;width:40%;height:40px}
select{top:60px}</style>
<input id=field autofocus autocomplete=off><select id=list><option>fern<option>moss</select>
<script>
const name = location.pathname.slice(1);
const tell = () => document.title = [name, field.value, list.value].join("|");
tell();
field.oninput = () => {
  tell();
  if (field.value.endsWith("!")) location = "/notes.txt";
};
// Forms often go on to the next field after a choice.
list.onchange = () => { tell(); field.focus(); };
</script>"""


def check_typing(key, window, snapshot, compare):
    """Open pages with a focused field and type without a single click.

    Gecko builds a spare window about a second after a tab opens. Nothing that
    appears in the meantime may take the keyboard from the page.
    """

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            notes = self.path == "/notes.txt"
            self.send_response(200)
            self.send_header("Content-Type", "text/plain" if notes else "text/html")
            if notes:
                self.send_header("Content-Disposition", "attachment")
            self.end_headers()
            self.wfile.write(b"Terns follow the ferry." if notes else FIELD)

        def log_message(self, *args):
            pass

    def title():
        return checked("xdotool", "getwindowname", window).decode().strip()

    def write(text):
        checked("xdotool", "type", "--delay", "24", text)

    def enter(shortcut, value):
        key(shortcut)
        checked("xdotool", "type", "--delay", "19", value)
        key("Return")

    fields = {}
    picked = {}

    def shown(name):
        expected = f"{name}|{fields[name]}|{picked.get(name, 'fern')} · Mellow Next"
        try:
            wait_for(lambda: title() == expected, 12)
        except TimeoutError as error:
            raise AssertionError(f"Expected {expected!r}, saw {title()!r}") from error

    def typed(name, text):
        write(text)
        fields[name] += text
        shown(name)

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        Thread(target=server.serve_forever, daemon=True).start()
        base = f"http://127.0.0.1:{server.server_port}/"

        def open_page(name, pause):
            fields[name] = ""
            enter("ctrl+t", base + name)
            wait_for(lambda: title() == f"{name}||fern · Mellow Next", 25)
            time.sleep(pause)
            typed(name, "reed")

        try:
            for engine in ("Chromium", "Gecko"):
                if engine == "Gecko":
                    enter("ctrl+shift+n", "Gecko")
                    wait_for(lambda: title() == "Mellow Next")
                    enter("ctrl+t", "> default engine")
                    key("Down")
                    key("Down")
                    key("Return")
                tabs = [f"{engine}{i}" for i in range(1, 7 if engine == "Gecko" else 3)]
                # A spare window opens a second after each of these tabs. Type
                # after that, and once more right after the tab has taken one.
                for i, name in enumerate(tabs):
                    open_page(name, 0.3 if i == 3 else 2.5)
                    time.sleep(1.2)
                    typed(name, "s")
                last = tabs[-1]
                # An older tab, and back to the one that took the last window.
                for place, name in ((1, tabs[0]), (len(tabs), last), (2, tabs[1])):
                    key(f"ctrl+{place}")
                    time.sleep(1.5)
                    typed(name, "a")
                current = tabs[1]
                # The list opens over the page and closes again.
                key("Tab")
                key("space")
                time.sleep(0.5)
                key("Down")
                key("Return")
                picked[current] = "moss"
                shown(current)
                key("End")
                typed(current, "b")
                # A download asks first. Cancel it.
                before = snapshot().tobytes()
                typed(current, "!")
                wait_for(lambda: snapshot().tobytes() != before)
                time.sleep(0.8)
                key("Escape")
                time.sleep(0.6)
                typed(current, "c")
                # Finder comes and goes above the page.
                key("ctrl+t")
                time.sleep(0.3)
                key("Escape")
                typed(current, "d")
                if compare:
                    key("ctrl+e")
                    for _ in range(5):
                        key("Down")
                    key("Return")
                    key("Down")
                    key("Return")
                    wait_for(lambda: title().startswith("Compare engines"), 12)
                    time.sleep(3)
                    key("ctrl+w")
                    if title().startswith("Compare engines"):
                        key("Down")
                        key("Return")
                    shown(current)
                    time.sleep(1.5)
                    typed(current, "e")
                print(f"{engine} kept the keyboard in {len(tabs)} new tabs, older tabs and behind everything that opened.")
        finally:
            server.shutdown()


CHOICES = """<!doctype html><meta charset=utf-8><title>Choices</title>
<style>body{margin:0;background:#1470d0}button{position:fixed;font-size:16px}
#trail{left:10%%;top:8%%;width:30%%;height:12%%}
[role=dialog]{position:fixed;left:8%%;top:30%%;width:84%%;height:55%%;background:#fff;padding:12px;box-sizing:border-box}
[role=dialog] button{left:20%%;top:65%%;width:60%%;height:12%%}</style>
<button id=trail>View trail</button>
<div role=dialog aria-labelledby=about><h2 id=about>%s</h2>
<p>%s</p><button id=choice>%s</button></div><script>
const tell = (what) => fetch("/heard" + location.pathname + "/" + what, {method: "POST"});
trail.onclick = () => tell("trail");
choice.onclick = () => { tell("choice"); choice.parentElement.remove(); };
onload = () => tell("ready");
</script>"""
PAGES = {
    "/cookies": ("We use cookies", "They remember your choices here.", "Accept all"),
    "/terms": ("Terms of Use and Cookie Policy", "Please read both.", "I agree"),
}


def check_following(key, left, top, width, height, scale, read_title):
    """A new comparison only follows. Mirroring asks first."""
    heard = Counter()

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            page = PAGES.get(self.path)
            self.send_response(200 if page else 404)
            self.send_header("Content-Type", "text/html")
            self.end_headers()
            if page:
                self.wfile.write((CHOICES % page).encode())

        def do_POST(self):
            agent = self.headers.get("User-Agent", "")
            pane = 1 if "Firefox/" in agent else 0
            heard[self.path.removeprefix("/heard"), pane] += 1
            self.send_response(204)
            self.end_headers()

        def log_message(self, *args):
            pass

    w = (width / scale - 232 - 7 - 6) // 2
    h = height / scale - 14 - 26

    def press(pane, x, y):
        checked(
            "xdotool",
            "mousemove",
            str(round(left + scale * (232 + pane * (w + 6) + x * w))),
            str(round(top + scale * (7 + y * h))),
        )
        time.sleep(0.4)
        checked("xdotool", "click", "1")

    def choose(n):
        for _ in range(n):
            key("Down")
        key("Return")

    def both(what):
        wait_for(lambda: heard[what, 0] and heard[what, 1], 25)

    def only_leading(what, count=1):
        wait_for(lambda: heard[what, 0] == count)
        time.sleep(2)
        assert (heard[what, 0], heard[what, 1]) == (count, 0), heard

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        Thread(target=server.serve_forever, daemon=True).start()
        try:
            for page in PAGES:
                key("ctrl+t")
                checked(
                    "xdotool", "type", "--delay", "18",
                    f"http://127.0.0.1:{server.server_port}{page}",
                )
                key("Return")
                wait_for(lambda ready=page + "/ready": heard[ready, 0] == 1, 25)
                time.sleep(0.6)
                heard.clear()
                key("ctrl+e")
                choose(5)
                choose(1)
                wait_for(lambda: read_title().startswith(b"Compare engines"), 12)
                both(page + "/ready")
                time.sleep(2)
                press(0, 0.25, 0.14)
                only_leading(page + "/trail")
                press(0, 0.5, 0.72)
                if page == "/cookies":
                    both("/cookies/choice")
                    # Asking and declining changes nothing.
                    key("ctrl+shift+k")
                    time.sleep(0.4)
                    key("Escape")
                    press(0, 0.25, 0.14)
                    only_leading("/cookies/trail", 2)
                    key("ctrl+shift+k")
                    choose(1)
                    time.sleep(0.5)
                    press(0, 0.25, 0.14)
                    both("/cookies/trail")
                else:
                    # Agreeing to terms is more than a choice about cookies.
                    only_leading("/terms/choice")
                key("ctrl+w")
                if read_title().startswith(b"Compare engines"):
                    choose(1)
                wait_for(lambda: not read_title().startswith(b"Compare engines"))
            print("A comparison only followed. It repeated a cookie choice, not an agreement to terms. Mirroring asked first.")
        except Exception:
            print("Following check", read_title(), heard)
            raise
        finally:
            server.shutdown()


def check_site_data(engine, key, title, pixel, restart, home):
    def owners():
        return site_owners(home)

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
            shown(green)
            assert visits == before + Counter({"/field-check": 1}), visits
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


def check_menu(key, window, width, height, snapshot, pixel):
    checks = runpy.run_path(ROOT / "scripts/browser-smoke.py")
    blue, gecko, green, plum = (
        tuple(bytes.fromhex(checks[color])) for color in ("BLUE", "GECKO", "GREEN", "PLUM")
    )

    def title():
        return checked("xdotool", "getwindowname", window).decode().strip()

    def center():
        return pixel(snapshot(), width * 0.6, height * 0.5)

    def overlay():
        return pixel(snapshot(), width * 0.5, height * 0.23)

    def enter(shortcut, value):
        key(shortcut)
        checked("xdotool", "type", "--delay", "19", value)
        key("Return")

    def shown(name, expected, seconds=10):
        wait_for(lambda: title() == name and matches(center(), expected), seconds)

    with checks["site"]() as (base, visits, _):
        for index, engine in enumerate(("Chromium", "Gecko"), start=1):
            if engine == "Gecko":
                enter("ctrl+shift+n", "Gecko")
                wait_for(lambda: title() == checks["EMPTY"])
                enter("ctrl+t", "> default engine")
                key("Down")
                key("Down")
                key("Return")
            enter("ctrl+t", base + "/lake")
            shown("Lake journal · Mellow Next", gecko if engine == "Gecko" else blue, seconds=25)
            time.sleep(0.25)
            checked("xdotool", "type", "--delay", "24", checks["DRAFT"])
            shown("Lake journal · Mellow Next", green)
            # Send separate presses without the pause between key() calls.
            key("ctrl+t")
            checked("xdotool", "type", "--delay", "19", base + "/ridge")
            checked(
                "xdotool", "key", "--clearmodifiers", "--delay", "0", "Return", "Return", "Return"
            )
            shown("Marble Ridge · Mellow Next", plum, seconds=25)
            assert visits == {"/lake": index, "/ridge": index}, visits
            # While editing a sheet, Shift+F10 must not open the tab menu and
            # Escape must cancel the edit without touching the tab.
            key("F2")
            wait_for(lambda: not matches(overlay(), plum))
            key("shift+F10")
            assert not matches(overlay(), plum), f"{engine} dismissed Rename on Shift+F10"
            checked("xdotool", "type", "--delay", "24", "Temp")
            key("Escape")
            wait_for(lambda: matches(overlay(), plum))
            shown("Marble Ridge · Mellow Next", plum)

            checked("xdotool", "key", "--clearmodifiers", "F2")
            wait_for(lambda: not matches(overlay(), plum))
            checked("xdotool", "type", "--delay", "19", "North Ridge")
            assert checked("xdotool", "getwindowfocus").decode().strip() == window
            checked("xdotool", "key", "--clearmodifiers", "Return")
            shown("North Ridge · Mellow Next", plum)
            wait_for(lambda: matches(overlay(), plum))
            assert checked("xdotool", "getwindowfocus").decode().strip() == window

            # Shift+F10 opens the active tab's menu; Return chooses Add to
            # Essentials, moving it ahead of Lake journal without disturbing
            # Lake journal's draft.
            key("shift+F10")
            key("Return")
            # Lake must be last even if a duplicate Ridge never loaded.
            key("ctrl+9")
            shown("Lake journal · Mellow Next", green)
            key("ctrl+1")
            shown("North Ridge · Mellow Next", plum)
            # On an Essential tab, Return chooses Move back to tabs, restoring
            # the original order and leaving Essentials empty for the next pass.
            key("shift+F10")
            key("Return")
            key("ctrl+1")
            shown("Lake journal · Mellow Next", green)
            key("ctrl+2")
            shown("North Ridge · Mellow Next", plum)
            # Open a folder's menu from Finder and cancel its Rename sheet.
            enter("ctrl+n", "Trips")
            enter("ctrl+t", "> folder menu")
            key("Down")
            key("Down")
            key("Return")
            wait_for(lambda: not matches(overlay(), plum))
            key("Escape")
            wait_for(lambda: matches(overlay(), plum))
            shown("North Ridge · Mellow Next", plum)
            assert visits == {"/lake": index, "/ridge": index}, visits
            print(
                f"{engine} opened tab and folder menus by keyboard, moved a tab to Essentials and back, and kept the other tab's draft."
            )
