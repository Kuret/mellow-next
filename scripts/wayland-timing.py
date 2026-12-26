#!/usr/bin/env python3
"""Measure GPUI sidebar changes on a private headless display with real pixels."""

import argparse
import json
import math
import os
import re
import resource
import signal
import subprocess as sp
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / "target/release"
WIDTH = 1000


def checked(*args):
    return sp.check_output(args, timeout=6)


def wait_for(test, seconds=10):
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        result = test()
        if result:
            return result
        time.sleep(0.01)
    raise TimeoutError(f"Timed out waiting for {test.__name__}")


def sway(*args):
    return json.loads(checked("swaymsg", "-r", *args))


def windows():
    def visit(node):
        if node.get("app_id") == "app.mellownext.lab":
            yield node
        for child in node.get("nodes", []):
            yield from visit(child)

    return list(visit(sway("-t", "get_tree")))


def capture(count):
    # The first row and the edit marker are in the same compositor frame.
    width = count * WIDTH
    ppm = checked("grim", "-g", f"0,0 {width}x214", "-t", "ppm", "-")
    magic, size, maximum, rgb = ppm.split(b"\n", 3)
    if (magic, size, maximum) != (b"P6", f"{width} 214".encode(), b"255"):
        raise ValueError("Unexpected capture format or scale.")

    def pixels(origin, x, y, w, h):
        start = (origin + width * y + x) * 3
        return b"".join(rgb[i : i + w * 3] for i in range(start, start + h * width * 3, width * 3))

    ids, tabs = [], []
    for origin in range(0, width, WIDTH):
        ids.append(pixels(origin, 374, 19, 92, 30))
        # Letter strokes are present with either the selected or normal row colors.
        row = pixels(origin, 48, 174, 134, 30)[::3]
        tabs.append(max(row) - min(row) > 85)
    return ids, tabs


def measure(directory, count, pairs, trace, skew=None):
    children = []

    def start(name, *args, env=None):
        with (directory / name).open("wb") as stream:
            child = sp.Popen(args, stdin=sp.DEVNULL, stdout=stream, stderr=sp.STDOUT, env=env)
        children.append(child)
        return child

    try:
        # Never connect a virtual keyboard or capture tool to a user session.
        for key in (
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "WAYLAND_SOCKET",
            "SWAYSOCK",
            "HYPRLAND_INSTANCE_SIGNATURE",
            "I3SOCK",
        ):
            os.environ.pop(key, None)
        os.environ.update(
            XDG_RUNTIME_DIR=str(directory),
            XDG_CONFIG_HOME=str(directory / "config"),
            XDG_DATA_HOME=str(directory / "data"),
            XDG_CACHE_HOME=str(directory / "cache"),
            XDG_SESSION_TYPE="wayland",
            WLR_BACKENDS="headless",
            WLR_RENDERER="pixman",
            WLR_LIBINPUT_NO_DEVICES="1",
            DBUS_SESSION_BUS_ADDRESS="unix:path=" + str(directory / "bus"),
        )
        config = directory / "sway.conf"
        config.write_text(
            f"output * mode {count * WIDTH}x760\ndefault_border none\n"
            "xwayland disable\nfocus_follows_mouse no\n"
        )
        start("compositor", "sway", "-c", config)
        ipc = wait_for(lambda: next(directory.glob("sway-ipc*.sock"), None))
        wayland = wait_for(
            lambda: next((p for p in directory.glob("wayland-*") if p.is_socket()), None)
        )
        os.environ.update(SWAYSOCK=str(ipc), WAYLAND_DISPLAY=wayland.name)
        if [o["name"] for o in sway("-t", "get_outputs")] != ["HEADLESS-1"]:
            raise RuntimeError("The test display must have one headless output.")
        db = directory / "profiles"
        start("relay", BIN / "mellow-lab", "local", db, str(count))
        wait_for(
            lambda: (
                (db / f"peer-{count}.mellow.json").is_file()
                and (directory / "relay").stat().st_size
            )
        )
        start("keyboard", "wtype", "-k", "Escape", "-s", "3600000")
        time.sleep(0.2)
        logs = []
        for i in range(1, count + 1):
            env = os.environ.copy()
            if skew:
                # Alter only the test clients' real-time clocks. Input and
                # capture timestamps share the host monotonic clock.
                offset = "+7d" if i % 2 else "-7d"
                env.update(
                    LD_PRELOAD=str(skew),
                    FAKETIME=offset,
                    FAKETIME_DONT_FAKE_MONOTONIC="1",
                    FAKETIME_NO_CACHE="1",
                )
                measured = int(sp.check_output(["date", "+%s"], env=env)) - time.time()
                if abs(measured - (604800 if i % 2 else -604800)) > 2:
                    raise RuntimeError("The test clock offset did not take effect.")
            logs.append(directory / f"peer-{i}")
            start(
                logs[-1].name,
                BIN / "mellow-desktop",
                "--data",
                directory / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
                "--name",
                f"Peer {i}",
                "--trace",
                env=env,
            )
            wait_for(lambda expected=i: len(windows()) == expected)
        if any(w["rect"]["width"] != WIDTH for w in windows()):
            raise RuntimeError("Unexpected sidebar geometry.")
        time.sleep(0.7)
        before, tabs = capture(count)
        if any(tabs) or len(set(before)) != 1:
            raise RuntimeError("The empty sidebars disagree.")
        values = []
        offsets = [0] * count
        for n in range(2 * pairs):
            sender = (n // 2) % count + 1
            opening = n % 2 == 0
            if not sway(f'[title="Peer {sender}"] focus')[0]["success"]:
                raise RuntimeError("Could not focus the sender.")
            launched_ns = time.monotonic_ns()
            observations = []
            checked("wtype", "-s", "15", "-M", "ctrl", "-k", "t" if opening else "w", "-m", "ctrl")
            while True:
                ids, tabs = capture(count)
                read_ns = time.monotonic_ns()
                observations.append((read_ns, ids, tabs))
                elapsed = (read_ns - launched_ns) // 1000
                if len(set(ids)) == 1 and ids != before and tabs == [opening] * count:
                    break
                if elapsed >= 5_000_000:
                    trace.write(
                        json.dumps({"action": n + 1, "sender": sender, "timeout_us": elapsed})
                        + "\n"
                    )
                    raise TimeoutError(
                        f"Edit {n + 1} did not reach all windows. Visible tabs {tabs}"
                    )
            before = ids

            def common_edit():
                chunks = []
                for log, offset in zip(logs, offsets, strict=True):
                    with log.open("rb") as stream:
                        stream.seek(offset)
                        chunks.append(stream.read())
                markers = [
                    re.search(rb"frame_callback seq=\d+ edit=([A-F0-9]{6})\n", c) for c in chunks
                ]
                if all(markers) and len({m[1] for m in markers}) == 1:
                    for i, marker in enumerate(markers):
                        offsets[i] += marker.end()
                    return markers[0][1].decode(), chunks

            # Trace callbacks only identify the edit. They never stop the clock.
            edit, records = wait_for(common_edit)
            start_ns = int(re.search(rb"input_ns=(\d+)", records[sender - 1])[1])
            if not launched_ns <= start_ns < read_ns:
                raise RuntimeError("The input and observation clocks disagree.")
            visible = [
                next(
                    (t - start_ns) // 1000
                    for t, codes, states in observations
                    if t >= start_ns and codes[i] == ids[i] and states[i] == opening
                )
                for i in range(count)
            ]
            elapsed = max(t for i, t in enumerate(visible, start=1) if i != sender)
            trace.write(
                json.dumps(
                    {
                        "action": n + 1,
                        "sender": sender,
                        "edit": edit,
                        "kind": "open" if opening else "close",
                        "visible_us": visible,
                        "slowest_peer_us": elapsed,
                    }
                )
                + "\n"
            )
            trace.flush()
            values.append(elapsed)
        values.sort()
        print(
            json.dumps(
                {
                    "scope": "headless_sway",
                    "clock_skew_days": [7 if i % 2 else -7 for i in range(1, count + 1)]
                    if skew
                    else None,
                    "metric": "input_to_slowest_peer_pixels_upper_bound",
                    "clients": count,
                    "actions": len(values),
                    "p50_us": values[math.ceil(0.5 * len(values)) - 1],
                    "p95_us": values[math.ceil(0.95 * len(values)) - 1],
                    "p99_us": values[math.ceil(0.99 * len(values)) - 1],
                    "worst_us": values[-1],
                    "one_second_misses": sum(v >= 1_000_000 for v in values),
                }
            )
        )
    except BaseException:
        for path in (directory / "compositor", directory / "peer-1", directory / "relay"):
            if path.is_file():
                print(path.name, path.read_text(errors="replace")[-800:])
        raise
    finally:
        for child in reversed(children):
            if child.poll() is None:
                child.terminate()
            try:
                child.wait(timeout=3)
            except sp.TimeoutExpired:
                child.kill()
                child.wait()


def interrupt(signum, _frame):
    raise SystemExit(128 + signum)


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, interrupt)
    started = time.monotonic()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("peers", type=int, choices=[2, 5])
    parser.add_argument("pairs", type=int, help="number of open and close pairs")
    parser.add_argument("trace", type=Path, help="new JSONL output file")
    parser.add_argument(
        "--clock-skew",
        type=Path,
        metavar="LIBFAKETIME",
        help="use this libfaketime library to shift alternate client clocks by plus or minus seven days",
    )
    args = parser.parse_args()
    if args.clock_skew:
        args.clock_skew = args.clock_skew.resolve()
        if not args.clock_skew.is_file():
            parser.error("The --clock-skew path must point to a libfaketime shared library.")
    if args.pairs <= 0:
        parser.error("Choose at least one pair.")
    with (
        tempfile.TemporaryDirectory(prefix="mellow-screen-") as tmp,
        args.trace.open("x") as output,
    ):
        measure(Path(tmp), args.peers, args.pairs, output, args.clock_skew)
    own = resource.getrusage(resource.RUSAGE_SELF)
    children = resource.getrusage(resource.RUSAGE_CHILDREN)
    print(
        json.dumps(
            {
                "scope": "whole_test_including_capture",
                "elapsed_s": time.monotonic() - started,
                "cpu_s": own.ru_utime + own.ru_stime + children.ru_utime + children.ru_stime,
            }
        )
    )
