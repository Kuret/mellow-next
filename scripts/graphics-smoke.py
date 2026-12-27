#!/usr/bin/env python3
"""Check an animated WebGL page through the GPUI window on private Sway."""

import argparse
import os
import re
import tempfile
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread

from wayland_test import BIN, checked, private_display, sway, wait_for, windows

PAGE = b"""<!doctype html>
<title>WebGL unavailable</title>
<style>*{margin:0}canvas{display:block;width:100vw;height:100vh}</style>
<canvas id=surface></canvas>
<script>
  const gl=surface.getContext('webgl2',{antialias:false, alpha:false});
  const info=gl.getExtension('WEBGL_debug_renderer_info');
  document.title='WebGL2 '+(info ? gl.getParameter(info.UNMASKED_RENDERER_WEBGL) : 'unknown');
  let frame=0;
  function paint() {
    const scale=devicePixelRatio, w=Math.round(innerWidth*scale), h=Math.round(innerHeight*scale);
    if(surface.width!==w || surface.height!==h) {
      surface.width=w;
      surface.height=h;
    }
    function fill(x,y,width,height,r,g,b) {
      gl.scissor(x,y,width,height);
      gl.clearColor(r/255,g/255,b/255,1);
      gl.clear(gl.COLOR_BUFFER_BIT);
    }
    gl.enable(gl.SCISSOR_TEST);
    frame=(frame+1)%256;
    fill(0,0,w,h,64,frame,191);
    fill(0,h-95*scale,95*scale,95*scale,48*scale,80,219);
    fill(w-95*scale,0,95*scale,95*scale,229,48*scale,110);
    requestAnimationFrame(paint);
  }
  requestAnimationFrame(paint);
</script>"""


@contextmanager
def site():
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            if self.path != "/animation":
                self.send_error(404)
                return
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.send_header("Content-Length", str(len(PAGE)))
            self.end_headers()
            self.wfile.write(PAGE)

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = Thread(target=server.serve_forever)
        thread.start()
        try:
            yield f"http://127.0.0.1:{server.server_port}/animation"
        finally:
            server.shutdown()
            thread.join()


def pixel(x, y):
    return checked("grim", "-g", f"{x},{y} 1x1", "-t", "ppm", "-")[-3:]


def matches(rgb, color):
    return all(b is None or abs(a - b) <= 2 for a, b in zip(rgb, color, strict=True))


def window():
    return next(iter(windows("app.mellownext")), None)


def inspect(path):
    data = path.read_text(errors="replace")
    if any(
        v in data for v in ("Validation Error", "VUID-", "panicked at", "ERROR / SPEC")
    ):
        raise RuntimeError("Renderer failure", data[-1200:])
    return data


def exercise_scale(scale, log, mode, timings):
    width, height = int(1440 * scale), int(918 * scale)
    if not all(
        r["success"]
        for r in sway(
            "output",
            "HEADLESS-1",
            "mode",
            f"{width}x{height}",
            "scale",
            str(scale),
        )
    ):
        raise RuntimeError("Could not change output scale.")
    wait_for(lambda: window()["rect"]["width"] == 1440)
    wait_for(lambda: matches(pixel(285, 55), (48 * scale, 80, 219)))
    wait_for(lambda: matches(pixel(1380, 855), (229, 48 * scale, 110)))
    samples = set()

    def motion():
        rgb = pixel(837, 530)
        if matches(rgb, (64, None, 191)):
            samples.add(rgb[1])
        return len(samples) >= 16

    wait_for(motion)
    print(
        f"{scale}x. Verified both corners, orientation and {len(samples)} different WebGL frames on the display."
    )
    if timings:
        # Each grim snapshot includes compositor work. Discard its sampling
        # window before measuring 120 imports with no screen capture running.
        before = len(inspect(log))

        def reading():
            for row in inspect(log)[before:].splitlines():
                match = re.fullmatch(rf"{mode} imports [0-9]+ (\d+)x(\d+) .*", row)
                if (
                    match
                    and abs(int(match[1]) - 1201 * scale) < 3
                    and abs(int(match[2]) - 904 * scale) < 3
                ):
                    return row

        wait_for(reading, seconds=30)
        before = len(inspect(log))
        print(wait_for(reading, seconds=30))
    checked("wtype", "-M", "ctrl", "-k", "l", "-m", "ctrl")
    wait_for(lambda: not matches(pixel(720, 240), (64, None, 191)))
    checked("wtype", "-k", "Escape")
    wait_for(lambda: matches(pixel(720, 240), (64, None, 191)))


def animate(root, options):
    with (
        site() as url,
        private_display(root, 2, 720, 918) as (start, profiles),
    ):
        env = dict(os.environ, MELLOW_ACCELERATED="shared", MELLOW_GRAPHICS_TRACE="1")
        if options.validate:
            env.update(VK_INSTANCE_LAYERS="VK_LAYER_KHRONOS_validation")
        if options.window_icd:
            env.update(VK_DRIVER_FILES=str(options.window_icd.resolve(strict=True)))
        log = root / "peer-1"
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
        checked(
            "wtype",
            "-s",
            "250",
            "-M",
            "ctrl",
            "-k",
            "t",
            "-m",
            "ctrl",
            "-s",
            "100",
            "-d",
            "5",
            url,
            "-s",
            "50",
            "-k",
            "Return",
        )
        wait_for(lambda: window()["name"].startswith("WebGL2 "), seconds=20)
        print(window()["name"])
        mode = "Readback" if options.expect_readback else "Vulkan"
        wait_for(lambda: mode + " texture " in inspect(log))
        counts = []
        for scale in [1, 1.5, 2, 1]:
            exercise_scale(scale, log, mode, options.timings)
            counts.append(sum(1 for _ in Path(f"/proc/{process.pid}/fd").iterdir()))
        if counts[-1] > counts[0] + 24:
            raise RuntimeError("Too many open descriptors after rescaling.", counts)
        print(f"Open descriptors after each scale pass {counts}")
        data = inspect(log)
        if not options.expect_readback and "Chromium readback" in data:
            raise RuntimeError("Unexpected fallback.", data[-500:])
        if process.poll() is not None:
            raise RuntimeError("The browser exited during the scale test.")
        print("Opened and dismissed Finder over the page at each scale.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--window-icd",
        type=Path,
        help="Use a different Vulkan driver for the shell alone.",
    )
    parser.add_argument("--expect-readback", action="store_true")
    parser.add_argument("--validate", action="store_true")
    parser.add_argument("--timings", action="store_true")
    args = parser.parse_args()
    if not os.environ.get("MELLOW_TEST_RENDER_NODE"):
        parser.error("Set MELLOW_TEST_RENDER_NODE to the DRM render node.")
    with tempfile.TemporaryDirectory(prefix="mellow-gpu-") as directory:
        animate(Path(directory), args)
