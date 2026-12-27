#!/usr/bin/env python3
"""Measure a real browser command through visible sidebar pixels on every peer."""

import argparse
import json
import math
import os
import resource
import subprocess as sp
import tempfile
import threading
import time
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from wayland_test import BIN, ROOT, checked, private_display, sway, wait_for, windows

APP = "app.mellownext"
WIDTH = 940
HEIGHT = 760
START = 126
STEP = 36
ROWS = 23
TIMEOUT_US = 5_000_000


@contextmanager
def site():
    loads = []

    class Article(BaseHTTPRequestHandler):
        def do_GET(self):
            if not self.path.startswith("/trail-") or not self.path[7:].isdigit():
                self.send_error(404)
                return
            number = int(self.path[7:])
            user_agent = self.headers.get("User-Agent", "")
            actual = (
                "Gecko"
                if "Firefox/" in user_agent
                else "Chromium"
                if "Chrome/" in user_agent
                else "Unknown"
            )
            loads.append((number, actual))
            body = f"<!doctype html><title>Trail {number}</title><body bgcolor='#4476ab'>Trail {number}".encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.send_header("Cache-Control", "no-store")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_):
            pass

    with ThreadingHTTPServer(("127.0.0.1", 0), Article) as http:
        server = threading.Thread(target=http.serve_forever, daemon=True)
        server.start()
        try:
            yield f"http://127.0.0.1:{http.server_port}", loads
        finally:
            http.shutdown()
            server.join()


def ink(rgb, stride, x, y):
    # Compare glyph strokes, not the fill. Hover, focus and selection can
    # change the background of an otherwise identical row.
    mask = set()
    for line in range(ROWS):
        base = (y + line) * stride + x * 3 + 1
        color = rgb[base + 14 * 3]
        for col, value in enumerate(rgb[base + 20 * 3 : base + 100 * 3 : 3]):
            if abs(value - color) > 38:
                mask.add(line * 80 + col)
    return mask


def capture(count):
    # All windows are sampled together, on the same display and clock.
    width = count * WIDTH
    height = STEP + ROWS
    begin = time.monotonic_ns()
    ppm = checked("grim", "-g", f"0,{START} {width}x{height}", "-t", "ppm", "-")
    captured = time.monotonic_ns()
    magic, size, maximum, rgb = ppm.split(b"\n", 3)
    if (magic, size, maximum, len(rgb)) != (
        b"P6",
        f"{width} {height}".encode(),
        b"255",
        width * height * 3,
    ):
        raise RuntimeError("Unexpected capture format or scale.")
    samples = [
        (ink(rgb, width * 3, x, 0), ink(rgb, width * 3, x, STEP))
        for x in range(0, width, WIDTH)
    ]
    return captured, (captured - begin) // 1000, samples


def visible(template, sample, opened):
    first, second = sample

    def same(row):
        return len(template.symmetric_difference(row)) <= len(template) // 5

    # Opening inserts the sole tab above New tab. Neither a blank frame
    # nor a highlight change can satisfy the complementary close test.
    if opened:
        return len(first) > 50 and not same(first) and same(second)
    return same(first) and len(second) < 10


def measure_action(trace, number, source, kind, templates, send, metadata):
    count = len(templates)
    observations = [None] * count
    samples = 0
    captured_us = 0
    start = time.monotonic_ns()
    send()
    while True:
        end, cost, frame = capture(count)
        elapsed = (end - start) // 1000
        captured_us = max(captured_us, cost)
        samples += 1
        for i, (template, sample) in enumerate(zip(templates, frame, strict=True)):
            if visible(template, sample, kind == "open"):
                if observations[i] is None:
                    observations[i] = elapsed
            else:
                observations[i] = None
        if None not in observations or elapsed >= TIMEOUT_US:
            break
    record = {
        **metadata,
        "action": number,
        "sender": source + 1,
        "kind": kind,
        "clients": count,
        "presented_us": observations,
        "elapsed_us": elapsed,
        "sender_us": observations[source],
        "remote_us": max(v for i, v in enumerate(observations) if i != source)
        if None not in observations
        else None,
        "samples": samples,
        "slowest_capture_us": captured_us,
        "timeout": None in observations,
    }
    trace.write(json.dumps(record) + "\n")
    trace.flush()
    if record["timeout"]:
        raise TimeoutError(record)
    return record


def control(pointer, cmd):
    if pointer.poll() is not None:
        raise RuntimeError("Private pointer stopped.")
    pointer.stdin.write((cmd + "\n").encode())
    pointer.stdin.flush()


def trial(root, count, pairs, trace, engine, rtt_ms):
    metadata = {"engine": engine, "rtt_ms": rtt_ms}
    pointer_binary = ROOT / "target/debug/examples/smoke-pointer"
    with (
        site() as (base, loads),
        private_display(root, count, WIDTH, HEIGHT, rtt_ms=rtt_ms) as (start, profiles),
    ):
        pointer = start("pointer", pointer_binary, root, stdin=sp.PIPE)
        wait_for(lambda: any(s["capabilities"] & 1 for s in sway("-t", "get_seats")))
        for i in range(1, count + 1):
            start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"store-{i}",
                "--profile",
                profiles / f"peer-{i}.mellow.json",
            )
            wait_for(lambda expected=i: len(windows(APP)) == expected, seconds=15)
        peers = sorted(windows(APP), key=lambda p: p["rect"]["x"])
        for i, window in enumerate(peers):
            rect = window["rect"]
            if (rect["x"], rect["y"], rect["width"], rect["height"]) != (
                i * WIDTH,
                0,
                WIDTH,
                HEIGHT,
            ):
                raise RuntimeError("Unexpected sidebar geometry.")

        def focus(n):
            if not sway(f"[pid={peers[n]['pid']}] focus")[0]["success"]:
                raise RuntimeError("Could not focus a browser window.")

        def title(n, text):
            return any(
                w["pid"] == peers[n]["pid"] and w["name"] == text for w in windows(APP)
            )

        time.sleep(0.65 + (rtt_ms or 0) * 0.004)
        if engine == "Gecko":
            focus(0)
            checked(
                "wtype",
                "-s",
                "100",
                "-M",
                "ctrl",
                "-k",
                "t",
                "-m",
                "ctrl",
                "-s",
                "150",
                "-d",
                "9",
                "> default engine",
                "-s",
                "80",
                "-k",
                "Return",
                "-s",
                "120",
                "-k",
                "Down",
                "-s",
                "80",
                "-k",
                "Down",
                "-s",
                "80",
                "-k",
                "Return",
            )
            time.sleep(0.6 + (rtt_ms or 0) * 0.003)
        _, _, initial = capture(count)
        templates = [first for first, _ in initial]
        if min(map(len, templates)) < 75 or not all(
            visible(templates[0], row, False) for row in initial
        ):
            raise RuntimeError("Could not calibrate the empty browser sidebars.")
        results = []
        for i in range(pairs):
            source = i % count
            closer = (source + 1 + i // count % (count - 1)) % count
            focus(source)
            # Prepare the text before starting the timer. The measured
            # command is Enter, including launching the virtual input tool.
            checked(
                "wtype",
                "-s",
                "35",
                "-M",
                "ctrl",
                "-k",
                "t",
                "-m",
                "ctrl",
                "-s",
                "95",
                "-d",
                "3",
                f"{base}/trail-{i + 1}",
                "-s",
                "70",
            )
            record = measure_action(
                trace,
                2 * i + 1,
                source,
                "open",
                templates,
                lambda: checked("wtype", "-k", "Return"),
                metadata,
            )
            results.append(record)
            # Page title and loading are outside the sync clock. Wait until
            # the real renderer reports the new title before closing remotely.
            wait_for(
                lambda n=source, round_id=i + 1: title(
                    n, f"Trail {round_id} · Mellow Next"
                ),
                seconds=15,
            )
            if len(loads) != i + 1 or loads[-1] != (i + 1, engine):
                raise RuntimeError("Unexpected fetch count or engine.", loads[-5:])
            focus(closer)
            control(pointer, f"move {closer * WIDTH + 74} 137 {WIDTH * count} {HEIGHT}")
            time.sleep(0.075)
            record = measure_action(
                trace,
                2 * i + 2,
                closer,
                "close",
                templates,
                lambda: control(pointer, "middle"),
                metadata,
            )
            results.append(record)
            wait_for(lambda n=source: title(n, "Mellow Next"))
        if loads != [(n, engine) for n in range(1, pairs + 1)]:
            raise RuntimeError("Unexpected page loads.", loads[-5:])
        return results


def describe(rows, field="elapsed_us"):
    samples = sorted(row[field] for row in rows)

    def percentile(p):
        return round(samples[math.ceil(len(samples) * p) - 1] / 1000, 2)

    return {
        "actions": len(rows),
        "p50_ms": percentile(0.5),
        "p95_ms": percentile(0.95),
        "p99_ms": percentile(0.99),
        "worst_ms": percentile(1),
        "over_100ms": sum(v > 100_000 for v in samples),
        "second_misses": sum(v >= 1_000_000 for v in samples),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--clients", choices=[2, 5], type=int, required=True)
    parser.add_argument("--pairs", type=int, default=10)
    parser.add_argument(
        "--rtt-ms", type=int, help="Upper bound on simulated round trip to the relay"
    )
    parser.add_argument("--engine", choices=["Chromium", "Gecko"], default="Chromium")
    parser.add_argument("--trace", type=Path, required=True)
    args = parser.parse_args()
    if not 1 <= args.pairs <= 10000:
        parser.error("Choose between 1 and 10,000 open/close pairs.")
    if args.rtt_ms is not None and not 1 <= args.rtt_ms <= 2000:
        parser.error("Choose a simulated round trip between 1 and 2,000 ms.")
    if not os.environ.get("MELLOW_CEF_OSR"):
        parser.error("Run through scripts/desktop-lab.sh or set MELLOW_CEF_OSR.")
    start = time.monotonic()
    with (
        args.trace.open("x") as trace,
        tempfile.TemporaryDirectory(prefix="mellow-pixels-") as directory,
    ):
        rows = trial(
            Path(directory), args.clients, args.pairs, trace, args.engine, args.rtt_ms
        )
    process = resource.getrusage(resource.RUSAGE_CHILDREN)
    print(
        json.dumps(
            {
                "clients": args.clients,
                "engine": args.engine,
                "rtt_ms": args.rtt_ms,
                "total_s": round(time.monotonic() - start, 2),
                "child_cpu_s": round(process.ru_utime + process.ru_stime, 2),
                "slowest_peer": describe(rows, "remote_us"),
                "all": describe(rows),
                **{
                    kind: describe([r for r in rows if r["kind"] == kind])
                    for kind in ("open", "close")
                },
            },
            indent=2,
        )
    )


if __name__ == "__main__":
    main()
