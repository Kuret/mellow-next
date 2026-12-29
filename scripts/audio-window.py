"""Exercise sound in a real browser window inside the private PipeWire test."""

import json
import os
import runpy
import select
import subprocess as sp
import sys
import time
from array import array
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread

from wayland_test import (
    BIN,
    checked,
    default_engine,
    has_pointer,
    key,
    private_display,
    renderer_children,
    wait_for,
    windows,
)


def expect_sound(expected):
    # Start a new monitor for each step. No samples survive the process.
    with sp.Popen(
        [
            "parec",
            "--server=unix:/run/sound/pulse/native",
            "--device=check.monitor",
            "--format=s16le",
            "--channels=1",
            "--rate=48000",
            "--latency-msec=20",
        ],
        stdout=sp.PIPE,
    ) as capture:
        try:
            end = time.monotonic() + 5
            duration = 0
            while (
                time.monotonic() < end and select.select([capture.stdout], [], [], 2)[0]
            ):
                data = array("h", capture.stdout.read(1920))
                if not data:
                    break
                level = max(map(abs, data))
                if (expected and level > 500) or (not expected and level < 20):
                    duration += len(data)
                    if duration >= 24000:
                        return
                else:
                    duration = 0
            raise RuntimeError(
                "Expected playback." if expected else "Expected silence."
            )
        finally:
            capture.terminate()


def page():
    if (
        os.environ.get("MELLOW_NULL_SINK") != "check"
        or not Path("/run/sound/pulse/native").is_socket()
        or Path("/dev/snd").exists()
    ):
        raise RuntimeError("Run the sound test through scripts/test-audio.sh.")
    folder = Path("/tmp/page")
    folder.mkdir()
    Path("/tmp/tone-a.webm").replace(folder / "check.webm")
    (folder / "index.html").write_text("""
        <!doctype html><meta charset="utf-8"><title>Field recording</title>
        <body style="margin:0;background:#1470d0">
        <video playsinline loop src="check.webm" style="width:100%;height:100vh;object-fit:fill"></video>
        <script>
        const film=document.querySelector("video")
        document.title = navigator.userAgent.includes("Gecko/") ?
            "Field recording Gecko" : "Field recording Chromium"
        film.onclick=()=>{film.play();film.requestFullscreen()}
        </script>
    """)

    class Clip(SimpleHTTPRequestHandler):
        def do_GET(self):
            if self.path == "/tone-a":
                self.path = "/index.html"
            super().do_GET()

    serve = partial(Clip, directory=folder)
    return ThreadingHTTPServer(("127.0.0.1", 0), serve)


def wine_sound(engine, key, window, left, top, width, height, snapshot):
    def enter(value):
        key("ctrl+t")
        checked("xdotool", "type", "--delay", "19", value)
        key("Return")

    def video(full=False):
        image = snapshot()
        x, y = (48, 96) if full else (left + width // 2, top + height // 2)
        return all(abs(c - 128) < 8 for c in image.getpixel((x, y)))

    def title():
        return checked("xdotool", "getwindowname", window).decode().strip()

    with page() as server:
        Thread(target=server.serve_forever, daemon=True).start()
        if engine == "Gecko":
            enter("> default engine")
            key("Down")
            key("Down")
            key("Return")
        enter(f"http://127.0.0.1:{server.server_port}/")
        wait_for(lambda: f"Field recording {engine}" in title(), 25)
        wait_for(video)
        checked(
            "xdotool",
            "mousemove",
            str(left + width // 2),
            str(top + height // 2),
            "sleep",
            "0.12",
            "click",
            "1",
        )
        wait_for(lambda: video(True), 15)
        expect_sound(True)
        print(engine, "played in full screen")
        key("Escape")
        wait_for(lambda: not video(True))
        key("ctrl+m")
        expect_sound(False)
        key("ctrl+m")
        expect_sound(True)
        key("ctrl+w")
        wait_for(lambda: "Field recording" not in title())
        expect_sound(False)
        server.shutdown()
        print(engine, "muted, restored sound and stopped on tab close")


def run(engine):
    assert engine in ("chromium", "gecko", "webkit", "ladybird")
    root = Path("/run/sound")
    assert os.environ["MELLOW_NULL_SINK"] == "check"
    assert Path(os.environ["XDG_RUNTIME_DIR"]) == root
    assert not Path("/dev/snd").exists()
    smoke = runpy.run_path(str(Path(__file__).with_name("browser-smoke.py")))
    width = smoke["WIDTH"]
    app = smoke["APP_ID"]
    with (
        page() as pages,
        private_display(root, 2, width) as (start, db),
    ):
        Thread(target=pages.serve_forever, daemon=True).start()
        pointer = start(
            "pointer",
            "/project/target/debug/examples/smoke-pointer",
            root,
            stdin=sp.PIPE,
        )
        wait_for(has_pointer)

        if engine == "ladybird":
            # The helper permits only disposable homes under the private /tmp.
            os.environ.update(
                MELLOW_LADYBIRD_SITE_PORT=str(pages.server_port), TMPDIR="/tmp"
            )

        def launch(i):
            client = start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )
            wait_for(lambda: len(windows(app)) == i)
            return client

        process = launch(1)
        other = launch(2)
        left = smoke["Window"](process)
        right = smoke["Window"](other)
        left.focus()
        time.sleep(0.35)
        if engine in ("gecko", "webkit"):
            default_engine(engine == "gecko", webkit=engine == "webkit")
        smoke["start_password_setup"]()
        smoke["type_password"]()
        smoke["type_password"]()
        smoke["protected_space"](left)
        path = "tone-a" if engine == "ladybird" else ""
        key("t", value=f"http://127.0.0.1:{pages.server_port}/{path}")
        left.pixel("808080", x=512, y=225, tolerance=7)
        left.title(smoke["PROTECTED_TITLE"])
        if engine == "ladybird":
            binary = Path(os.environ["MELLOW_LADYBIRD"]).resolve()
        elif engine == "webkit":
            binary = BIN / "webkit/mellow-webkit"
        else:
            binary = smoke["helper_binary"](engine == "gecko")
        (pid,) = renderer_children(process, binary)
        bounds = left.get()["rect"]
        for command in [
            f"move {bounds['x'] + 512} 225 {width * 2} {bounds['height']}",
            "press",
            "release",
        ]:
            pointer.stdin.write((command + "\n").encode())
            pointer.stdin.flush()
            time.sleep(0.06)
        wait_for(lambda: left.get()["fullscreen_mode"])
        left.pixel("808080", x=52, y=128, tolerance=7)
        expect_sound(True)
        print(engine, "played in full screen")
        checked("wtype", "-k", "Escape")
        wait_for(lambda: not left.get()["fullscreen_mode"])
        key("m")
        expect_sound(False)
        key("m")
        expect_sound(True)
        streams = checked("pactl", "--format=json", "list", "sink-inputs")
        assert json.loads(streams)
        assert b"Field recording" not in streams and b"127.0.0.1" not in streams
        print(engine, "muted and restored sound without showing a page title")
        with smoke["suspended"](process, binary, pid):
            key("l", shift=True)
            wait_for(smoke["no_protected_view"])
            expect_sound(False)
            wait_for(lambda: pid not in renderer_children(process, binary))
        right.title(smoke["EMPTY"])
        pages.shutdown()
        print(engine, "fell silent on lock")


if __name__ == "__main__":
    run(sys.argv[1])
