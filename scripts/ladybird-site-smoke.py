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
# Linux WebKit refuses clicks as a follower. Lead with it when all
# four pages must receive a mirrored click.
WEBKIT_LEADS = ("--engines", "WebKit", "Chromium", "Gecko", "Ladybird")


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
        <button id="a">Pick a walk</button><script>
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


def tap(send, x, y):
    send(f"move {x} {y} {WIDTH} {HEIGHT}")
    send("press")
    send("release")
    time.sleep(0.35)


def mirror(send):
    # A symbol-only wtype layout can map the shortcut to Escape in
    # nested Sway. Use the sidebar and confirm with the pointer.
    tap(send, 115, 605)
    tap(send, 220, 806)


def controls(send, check):
    def background(value):
        check(lambda image: matches(image, value, [350, 765, 1150, 1590]))

    background("0878b3")
    # Give all engines time to install the page listeners.
    time.sleep(0.6)
    mirror(send)
    send(f"move 1214 120 {WIDTH} {HEIGHT}")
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
    mirror(send)
    send(f"move 1214 120 {WIDTH} {HEIGHT}")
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
    mirror(send)
    send(f"move 1304 340 {WIDTH} {HEIGHT}")
    buttons(229, bytes.fromhex("ffffff"))
    send("press")
    send("release")
    buttons(229, green)
    check(lambda image: not any(last_stop(image, left) for left in edges))
    send(f"move 1174 622 {WIDTH} {HEIGHT}")
    send("wheel 8")
    check(lambda image: all(last_stop(image, left) for left in edges))
    send("wheel -8")
    check(lambda image: not any(last_stop(image, left) for left in edges))


def local_keys(root, command):
    # With Ladybird present, even in Mirror, only the leader gets typing.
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
        def type_word():
            checked(ROOT / "target/debug/examples/smoke-keys", work)
            time.sleep(0.25)

        def verify(color):
            check(
                lambda im: (
                    matches(im, "183460", [350, 765, 1150])
                    and matches(im, color, [1590])
                )
            )

        verify("183460")
        time.sleep(0.6)
        mirror(send)
        tap(send, 1602, 128)
        type_word()
        verify("098755")
        tap(send, 1602, 288)
        verify("87571a")
        type_word()
        verify("87571a")
        send(f"move 401 123 {WIDTH} {HEIGHT}")
        checked("wtype", "-s", "450", "-k", "Escape", "-s", "400")
        tap(send, 480, 256)  # Discard test data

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


def replay(root, command, site):
    panes = [350, 765, 1150, 1590]

    def run(name, folder, steps, color, *args, stopped=""):
        path = root / f"{name}.png"
        result = sp.run(
            [
                command,
                "--site",
                folder,
                "--save",
                path,
                *args,
                *(arg for step in steps for arg in ("--step", *step.split())),
            ],
            capture_output=True,
            check=False,
            text=True,
            timeout=110,
        )
        if result.returncode != int(bool(stopped)) or stopped not in result.stderr:
            raise RuntimeError(
                f"{name} exited with {result.returncode}. {result.stderr}"
            )
        if color is None:
            return path, result.stdout
        with Image.open(path) as image:
            expected = [color] * len(panes) if isinstance(color, str) else color
            colors = [bytes(image.getpixel((x, 389))[:3]).hex() for x in panes]
            if colors != expected:
                raise RuntimeError(f"{name} expected {expected}. Saw {colors}.")

    # Each engine supplies the constant locally. A wide panel and a
    # shifted field force an element lookup before the first insertion.
    fields = root / "sample fields"
    fields.mkdir()
    (fields / "index.html").write_text("""
        <!doctype html><meta charset="utf-8"><title>Find a trail</title>
        <style>
          html{background:#294452}
          input,textarea{position:absolute;top:50px;left:40px;width:120px;height:60px}
          textarea{top:160px}
          #busy{top:260px}
        </style>
        <input id=query type=search>
        <textarea id=note></textarea>
        <input id=busy>
        <script>
          if (navigator.userAgent.includes("Firefox")) {
            document.getElementById("query").style.left = "210px";
            document.getElementById("busy").value = "Local draft";
          }
          let count = 0, wrong = false, sample = false;
          for (const kind of ["click", "focusin", "beforeinput", "input"]) {
            document.addEventListener(kind, e => {
              const expected = count%2 ? "input" : "beforeinput";
              if (!count && e.target.id === "busy") sample = true;
              const field = sample ? "busy" : count<2 ? "query" : "note";
              if (kind !== expected || e.target.id !== field ||
                  e.inputType !== "insertText" || e.data !== "Café 42" ||
                  e.target.value !== (count%2 ? "Café 42" : "")) wrong = true;
              count++;
              document.documentElement.style.background =
                wrong || count > (sample ? 2 : 4) ? "#aa3626" :
                  count === (sample ? 2 : 4) ? "#087954" : "#834590";
            });
          }
        </script>
    """)
    run("insert sample", fields, ["sample 80 80", "lead Gecko", "sample 80 190"], "087954")
    # The pause overlay dims all panes. Only Gecko should keep its draft.
    skipped_gecko = ["097050", "27404e", "097050", "097050"]
    run("saved draft", fields, ["sample 80 290"], skipped_gecko, stopped="step 1 in Gecko")

    # Synthetic responses must work as same-origin requests. No page or
    # renderer can read the entire manifest through the static server.
    api = root / "api sample"
    api.mkdir()
    responses = root / "test responses.json"
    responses.write_text("""
        {
          "/api/stops?walk=ridge": {"json": ["North", "South"]},
          "/api/details": {"status": 503, "json": {"reason": "Offline"}},
          "/api/note": {"status": 204}
        }
    """)
    (api / "index.html").write_text("""
        <!doctype html><meta charset="utf-8"><title>Offline results</title>
        <body style="background:#ae4410"><script>
        async function check() {
            const url = '/api/stops?walk=ridge'
            const stops = await fetch(url)
            if (!stops.ok || (await stops.json())[1] !== 'South') return
            const meta = await fetch(url, {method: 'HEAD'})
            if (meta.status !== 200 || await meta.text() !== '') return
            const details = await fetch('/api/details')
            if (details.status !== 503 || (await details.json()).reason !== 'Offline') return
            const note = await fetch('/api/note')
            if (note.status !== 204 || await note.text() !== '') return
            const unmatched = await fetch('/api/stops?walk=lake')
            if (unmatched.status !== 404) return
            const manifest = await fetch('/.mellow-responses')
            if (manifest.status !== 404) return
            document.body.style.background = '#0a7155'
        }
        check().catch(() => document.body.style.background = '#a82535')
        </script>
    """)
    run("responses", api, ["wait 400"], "0a7155", "--spa", "--responses", responses)
    print("All four panes received the expected offline responses.")

    # The one-level change covers the whole page only in Ladybird. It
    # should stay below the default threshold outside the 50×60 marker.
    pixels = root / "pixels"
    pixels.mkdir()
    (pixels / "index.html").write_text("""
        <!doctype html><meta charset="utf-8"><title>Spot the difference</title>
        <style>
          html{background:#1470d0}
          .spot{position:absolute;left:40px;top:80px;width:50px;height:60px;background:#a67204}
        </style>
        <div></div>
        <script>
          if (navigator.userAgent.includes("Ladybird/")) {
            document.documentElement.style.background = "#1470d1"
            document.querySelector("div").className = "spot"
          }
        </script>
    """)
    path, report = run("highlights", pixels, ["differences"], None)
    for engine in ("Chromium", "Gecko", "WebKit"):
        assert f"{engine} vs Ladybird · 3000 of 358800 pixels differ" in report, report
    with Image.open(path) as image:
        for x in (296, 692, 1088):
            assert image.getpixel((x, 126))[:3] == (255, 162, 66)
            assert image.getpixel((x, 216))[:3] == (55, 55, 55)
        assert image.getpixel((1484, 126))[:3] == (166, 114, 4)
    path, report = run("exact", pixels, ["lead Chromium", "differences exact"], None)
    for engine in ("Gecko", "WebKit"):
        assert f"{engine} vs Chromium · 0 of 358800 pixels differ" in report, report
    assert "Ladybird vs Chromium · 358800 of 358800 pixels differ" in report, report
    with Image.open(path) as image:
        assert image.getpixel((1484, 216))[:3] == (255, 162, 66)
    print("The 3,000-pixel marker and the one-level color change both matched.")

    responsive = root / "responsive"
    responsive.mkdir()
    (responsive / "index.html").write_text("""
        <!doctype html><meta charset="utf-8"><title>Responsive layout</title>
        <style>
          html{background:#971f05}
          button{position:absolute;bottom:40px;right:60px;width:180px;height:120px}
          @media (max-width:500px){button{display:none}}
        </style>
        <button type="button">View ship</button>
        <script>
          const initial = innerWidth === 371 && innerHeight === 712
          let count = 0
          document.querySelector("button").onclick = e => {
            const pass = ++count === 1 && e.isTrusted && initial &&
              innerWidth === 1280 && innerHeight === 800
            document.documentElement.style.background = pass ? "#086c4e" : "#cc5511"
          }
        </script>
    """)
    path, _ = run(
        "responsive", responsive,
        ["viewport 371 712", "viewport 1280 800", "click 1130 700", "wait 250"], None, *WEBKIT_LEADS,
    )
    with Image.open(path) as image:
        for x in (625, 1418):
            for y in (229, 705):
                color = image.getpixel((x, y))[:3]
                assert color == (8, 108, 78), (x, y, color)
    # The comparison operates on full frames, even in a small preview.
    _, report = run("full frames", pixels, ["viewport 1280 800", "differences"], None)
    for engine in ("Chromium", "Gecko", "WebKit"):
        assert f"{engine} vs Ladybird · 3000 of 1024000 pixels differ" in report, report
    run("fit panes", site, ["viewport 360 720", "viewport fit"], "0878b3")
    print("All four engines loaded at 371 × 712 and accepted one click at 1280 × 800.")

    press = "click 125 100"
    run("hover", site, ["hover 125 100"], "5544cc")
    run(
        "history",
        site,
        [press, press, "wait 200", press, press],
        "086c4e",
        *WEBKIT_LEADS,
    )
    run("app", site, ["zoom 125", press], "826612", "--spa", *WEBKIT_LEADS)
    actions = root / "actions"
    actions.mkdir()
    (actions / "index.html").write_text("""
        <!doctype html><meta charset="utf-8"><title>Move a marker</title>
        <style>
          body { background:#294452 }
          #canvas { position:absolute; inset:50px 50px auto; height:140px }
          input { position:absolute; inset:230px 50px auto; height:100px }
        </style>
        <div id="canvas"></div><input aria-label="Marker">
        <script>
          let state = 0
          const canvas = document.querySelector('#canvas')
          canvas.onmousedown = e => { if (e.clientX < 140) state++ }
          canvas.onmousemove = e => { if (state === 1 && e.buttons === 1 && e.clientX > 160) state++ }
          canvas.onmouseup = () => {
            document.body.style.background = ++state === 3 ? '#087954' : '#f50000'
          }
          document.onkeydown = e => {
            document.body.style.background = state === 3 && e.key === 'ArrowRight' ? '#127f49' : '#f50000'
          }
          document.querySelector('input').onfocus = () => {
            state = 3
            document.body.style.background = '#087954'
          }
        </script>
    """)
    # WebKit leads the gesture. With Ladybird present only the leader
    # receives the arrow key. An unhandled gesture leaves the page blue.
    keyed = ["087954", "087954", "127f49", "087954"]
    run("drag", actions, ["drag 90 100 180 130", "key Right"], keyed, *WEBKIT_LEADS)
    run("field", actions, ["wait 50", "click 125 275", "key Right"], keyed, *WEBKIT_LEADS)
    # A WebKit follower must reject the click. The leader must never
    # receive the action after the refusal.
    run(
        "WebKit follower",
        actions,
        ["click 125 275", "key Right"],
        ["097050", "097050", "27404e", "097050"],
        stopped="step 1 in WebKit",
    )
    run(
        "outside",
        actions,
        ["lead Chromium", "drag 80 110 420 125", "key Right"],
        "27404e",
        stopped="step 2 in Chromium",
    )

    with (actions / "index.html").open("a") as page:
        page.write("""
          <script>
            canvas.setAttribute("role", "button")
            canvas.textContent = navigator.userAgent.includes("Firefox") ? "Lake" : "Hill"
            canvas.onmouseup = () => document.body.style.background = '#087954'
          </script>
        """)
    run(
        "mismatch", actions, [press, "key Right"], skipped_gecko,
        *WEBKIT_LEADS, stopped="step 1 in Gecko",
    )

    # All four helpers must understand the same checkbox state, even in a
    # fresh copy of the kit. Differ only in checkedness, never in the label.
    with (actions / "index.html").open("a") as page:
        page.write("""
          <script>
            const box = document.createElement('input')
            box.type = 'checkbox'
            box.id = 'route'
            box.setAttribute('aria-label', 'Lake')
            box.style.cssText = 'appearance:none;inset:50px 50px auto;height:140px;width:230px'
            box.checked = true
            box.onpointerdown = () => document.body.style.background = '#f50000'
            box.onchange = () => document.body.style.background = box.checked ? '#f50000' : '#127f49'
            canvas.replaceWith(box)
          </script>
        """)
    run("matching toggles", actions, [press], "127f49", *WEBKIT_LEADS)
    with (actions / "index.html").open("a") as page:
        page.write("""<script>box.checked = !navigator.userAgent.includes("Firefox")</script>""")
    # Gecko already shows the intended state. It should receive no
    # pointer event, while the other panes change once.
    run(
        "different toggles",
        actions,
        [press],
        ["127f49", "294452", "127f49", "127f49"],
        *WEBKIT_LEADS,
    )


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
                "WebKit,Chromium,Gecko,Ladybird",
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
        replay(root, command, site)
        interactive(root, controls, command, "--site", site, *WEBKIT_LEADS)
        local_keys(root, command)
        route_test = root / "router"
        route_test.mkdir()
        interactive(route_test, routes, command, "--site", site, "--spa", *WEBKIT_LEADS)
        if args.kit:
            trial = root / "guide"
            trial.mkdir()
            interactive(
                trial, guide, command, "--site", args.kit.resolve() / "example", *WEBKIT_LEADS
            )
            print("The guide switched walks and scrolled both ways in all four panes.")
        print(
            "Gecko and Ladybird saved a comparison. All four engines followed links and app routes."
        )


if __name__ == "__main__":
    main()
