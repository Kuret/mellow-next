"""Serve a local WebM with visible frame numbers and measure full-screen playback."""

import itertools
import re
import subprocess as sp
import time
from contextlib import contextmanager, suppress
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from queue import Empty, Full, Queue
from threading import Thread

WIDTH, HEIGHT = 1920, 1080
CELL = 48
BITS = 12
CELLS = BITS + 4
ORIGIN = (WIDTH - CELLS * CELL) // 2

PLAYER = b"""<!DOCTYPE html>
<title>Buffering</title>
<style>*{margin:0}video{display:block;width:100vw;height:100vh;object-fit:fill}</style>
<video id=film muted autoplay playsinline src="/test.webm"></video>
<script>
const film=document.getElementById('film');
film.onplaying=()=>document.title="Playing";
film.onerror=()=>document.title="Video error "+film.error.code;
document.addEventListener("keydown",event=>{
    if(event.key==="f" && !document.fullscreenElement) film.requestFullscreen();
});
let callbacks=0;
function presented(){
    callbacks++;
    film.requestVideoFrameCallback(presented);
}
film.requestVideoFrameCallback?.(presented);
function report(stage) {
    const q=film.getVideoPlaybackQuality?.();
    const counts=[Math.round(film.currentTime*1000), q?.totalVideoFrames??0,
        q?.droppedVideoFrames??0, callbacks, film.videoWidth, film.videoHeight];
    fetch("/"+stage+"/"+counts.join("/"),{cache:"no-store"});
}
document.addEventListener("fullscreenchange",()=>{
    if(!document.fullscreenElement) return;
    film.play();
    setTimeout(()=>{
        report("start");
        setTimeout(()=>report("end"),DURATION);
    },1000);
});
</script>"""


def render(path, fps, seconds):
    # The number is inside the compressed video. Neither compositor overlays
    # nor a page animation can advance it if decoding or presentation stalls.
    def box(cell, count, color):
        x = ORIGIN + cell * CELL
        return f"drawbox=x={x}:y=508:w={count * CELL}:h=64:t=fill:c={color}"

    filters = [box(0, CELLS, "black"), box(0, 1, "white"), box(CELLS - 1, 1, "white")]
    for bit in range(BITS):
        filters.append(box(2 + bit, 1, "white") + f":enable='bitand(n,{1 << bit})'")
    sp.run(
        [
            "ffmpeg",
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            f"testsrc2=size={WIDTH}x{HEIGHT}:rate={fps}:duration={seconds + 18}",
            "-an",
            "-vf",
            ",".join(filters),
            "-c:v",
            "libvpx-vp9",
            "-deadline",
            "realtime",
            "-cpu-used",
            "8",
            "-row-mt",
            "1",
            "-threads",
            "6",
            "-b:v",
            "4M",
            "-g",
            str(fps),
            path,
        ],
        check=True,
        timeout=180,
    )


def frame_number(cells):
    if len(cells) != CELLS:
        return None
    bits = []
    for pixel in cells:
        if max(pixel) < 60:
            bits.append(0)
        elif min(pixel) > 195:
            bits.append(1)
        else:
            return None
    if bits[:2] != [1, 0] or bits[-2:] != [0, 1]:
        return None
    return sum(value << bit for bit, value in enumerate(bits[2:-2]))


def byte_range(header, length):
    if not header:
        return 0, length
    if length <= 0:
        return None
    match = re.fullmatch(r"bytes=([0-9]{0,15})-([0-9]{0,15})", header)
    if not match or not any(match.groups()):
        return None
    start, end = match.groups()
    if not start:
        return (max(length - int(end), 0), length) if int(end) else None
    start = int(start)
    stop = min(length, int(end) + 1) if end else length
    return (start, stop) if start < stop else None


@contextmanager
def site(folder, fps, seconds, engine):
    path = Path(folder) / "test.webm"
    render(path, fps, seconds)
    page = PLAYER.replace(b"DURATION", str(seconds * 1000).encode("ascii"))
    reports = Queue(maxsize=2)
    endpoints = re.compile(r"/(start|end)" + r"/([0-9]{1,10})" * 6)

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            with suppress(ConnectionResetError, BrokenPipeError):
                self.send_media(True)

        def do_HEAD(self):
            self.send_media(False)

        def send_media(self, body):
            if self.headers.get("Host") != origin:
                return self.send_error(403)
            clip = self.path == "/test.webm"
            if report := endpoints.fullmatch(self.path):
                agent = self.headers.get("User-Agent", "")
                actual = next(
                    (
                        name
                        for marker, name in [
                            ("Firefox/", "Gecko"),
                            ("Chrome/", "Chromium"),
                            ("AppleWebKit/", "WebKit"),
                        ]
                        if marker in agent
                    ),
                    "Unknown",
                )
                if body:
                    with suppress(Full):
                        reports.put_nowait(
                            (
                                report[1] if actual == engine else "wrong engine",
                                tuple(map(int, report.groups()[1:])),
                                time.monotonic(),
                            )
                        )
                self.send_response(204)
                self.end_headers()
                return
            if self.path != "/" and not clip:
                return self.send_error(404)
            length = path.stat().st_size if clip else len(page)
            header = self.headers.get("Range") if clip else None
            extent = byte_range(header, length)
            if extent is None:
                self.send_response(416)
                self.send_header("Content-Range", f"bytes */{length}")
                self.end_headers()
                return
            start, stop = extent
            self.send_response(206 if header else 200)
            self.send_header("Content-Type", "video/webm" if clip else "text/html")
            self.send_header("Content-Length", str(stop - start))
            self.send_header("Cache-Control", "no-store")
            if clip:
                self.send_header("Accept-Ranges", "bytes")
            if header:
                self.send_header("Content-Range", f"bytes {start}-{stop - 1}/{length}")
            self.end_headers()
            if body and clip:
                with path.open("rb") as stream:
                    stream.seek(start)
                    while start < stop and (
                        chunk := stream.read(min(stop - start, 65536))
                    ):
                        self.wfile.write(chunk)
                        start += len(chunk)
            elif body:
                self.wfile.write(page)

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        origin = f"127.0.0.1:{server.server_port}"
        thread = Thread(target=server.serve_forever)
        thread.start()
        try:
            yield f"http://{origin}/", reports
        finally:
            server.shutdown()
            thread.join()


def sample_points(width):
    return [
        round((ORIGIN + (index + 0.5) * CELL) * width / WIDTH) for index in range(CELLS)
    ]


def receive(reports, expected, timeout):
    try:
        label, counts, timestamp = reports.get(timeout=timeout)
    except Empty:
        raise RuntimeError(f"The player never sent the {expected} report.") from None
    if label == "wrong engine":
        raise RuntimeError("The page opened in a different engine.")
    if label != expected:
        raise RuntimeError(f"Expected the {expected} report, but received {label}.")
    return counts, timestamp


def validate(initial, final, samples, rejected, elapsed, seconds, fps):
    if initial[4:] != (WIDTH, HEIGHT) or initial[4:] != final[4:]:
        raise RuntimeError("Unexpected video dimensions.", initial, final)
    media, total, dropped, callbacks = (
        b - a for a, b in zip(initial[:4], final[:4], strict=True)
    )
    print(
        f"The player’s clock advanced {media / 1000:.2f} s in a {fps} fps clip. "
        f"It reported {total} frames, {dropped} dropped frames and {callbacks} presentation callbacks."
    )
    if not samples:
        raise RuntimeError("No frame numbers appeared on the display.")
    for (_, previous), (_, number) in itertools.pairwise(samples):
        if number < previous:
            raise RuntimeError(f"Playback went backwards from {previous} to {number}.")
    intervals = [0] + [t for t, _ in samples] + [elapsed]
    worst = max(b - a for a, b in itertools.pairwise(intervals))
    drift = max(abs(n / fps - initial[0] / 1000 - t) for t, n in samples)
    span = samples[-1][1] - samples[0][1]
    print(
        f"Read {len(samples)} different frames on the display spanning {span} frame intervals. "
        f"The longest gap was {worst * 1000:.0f} ms. "
        f"The largest difference from the playback clock was {drift * 1000:.0f} ms. "
        f"{rejected} unreadable samples."
    )
    if worst > 0.5 or rejected > 2:
        raise RuntimeError("Playback stalled or the display lost the video.")
    if (
        elapsed < seconds - 0.5
        or abs(media / 1000 - elapsed) > 0.5
        or span < (media / 1000 - 0.55) * fps
        or drift > 0.5
    ):
        raise RuntimeError("The displayed frame numbers did not keep up with the clip.")


def measure(reports, sample, seconds, fps):
    initial, started = receive(reports, "start", timeout=12)
    previous = None
    samples = []
    rejected = 0
    while reports.empty() and time.monotonic() - started < seconds + 8:
        number = frame_number(sample())
        if number is None:
            rejected += 1
        elif number != previous:
            samples.append((time.monotonic() - started, number))
            previous = number
        time.sleep(0.018)
    final, ended = receive(reports, "end", timeout=2)
    validate(initial, final, samples, rejected, ended - started, seconds, fps)


def windows_playback(options, root, key, window, snapshot):
    from wayland_test import checked, wait_for
    from x11_test import client_rect

    def playing():
        title = checked("xdotool", "getwindowname", window)
        if title.startswith(b"Video error"):
            raise RuntimeError("The engine could not play the VP9 clip.")
        return title.startswith(b"Playing")

    def fullscreen():
        return client_rect(window)[-2:] == (w, h)

    def restored():
        return client_rect(window) == original

    def visit(value):
        key("ctrl+t")
        checked("xdotool", "type", "--delay", "19", value)
        key("Return")

    w, h = snapshot().size
    original = client_rect(window)
    cells = sample_points(w)

    def sample():
        image = snapshot()
        return [image.getpixel((x, h // 2)) for x in cells]

    with site(root, options.fps, options.seconds, options.video) as (url, reports):
        if options.video == "Gecko":
            visit("> default engine")
            key("Down")
            key("Down")
            key("Return")
        visit(url)
        wait_for(playing, seconds=25)
        key("f")
        wait_for(fullscreen)
        measure(reports, sample, options.seconds, options.fps)
        key("Escape")
        wait_for(restored)
        print("Escape restored the original window bounds.")
