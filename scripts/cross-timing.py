#!/usr/bin/env python3
"""Measure visible sync between Windows under Wine and Linux on one private X display."""

import argparse
import json
import os
import re
import runpy
import shutil
import subprocess as sp
import tempfile
import time
from contextlib import ExitStack, closing
from pathlib import Path

from PIL import Image
from wayland_test import BIN, ROOT, browser_relay, checked, wait_for, window_session
from x11_test import start_x
from Xlib import X, display

timing = runpy.run_path(ROOT / "scripts/browser-timing.py")
wine = runpy.run_path(ROOT / "scripts/windows-ui.py")
WIDTH, HEIGHT = timing["WIDTH"], timing["HEIGHT"]
SLOT = WIDTH + 26
STEP, ROWS = timing["STEP"], timing["ROWS"]


def destination(i, source, count):
    # Every pair crosses the platform boundary. Each Linux window gets
    # a turn closing a tab created on Windows.
    return 0 if source else 1 + (i // count) % (count - 1)


def new_window(known, child):
    def mapped():
        if child.poll() is not None:
            raise RuntimeError("The test browser exited before it opened a window.")
        result = sp.run(
            ["xdotool", "search", "--onlyvisible", "--name", "Mellow Next$"],
            check=False,
            capture_output=True,
            timeout=4,
        )
        windows = set(result.stdout.decode("ascii").split()) - set(known)
        if len(windows) == 1:
            return windows.pop()

    window = wait_for(mapped, seconds=35)
    checked(
        "xdotool",
        "windowsize",
        window,
        str(WIDTH),
        str(HEIGHT),
        "windowmove",
        window,
        str(len(known) * SLOT + 5),
        "20",
    )
    return window


def locations(connection, windows):
    screen = connection.screen().root
    result = []
    for i, key in enumerate(windows):
        window = connection.create_resource_object("window", int(key))
        pos = screen.translate_coords(window, 0, 0)
        size = window.get_geometry()
        if (size.width, size.height) != (WIDTH, HEIGHT) or not (
            i * SLOT <= pos.x <= (i + 1) * SLOT - WIDTH and 0 <= pos.y <= 140
        ):
            raise RuntimeError(
                "Unexpected sidebar geometry.", i, pos.x, pos.y, size.width, size.height
            )
        result.append((pos.x, pos.y + timing["START"]))
    return result


def sampler(connection, positions):
    # One GetImage request sees every window at the same instant.
    screen = connection.screen().root
    top = min(y for _, y in positions)
    width = max(x for x, _ in positions) + 100
    height = max(y for _, y in positions) + STEP + ROWS - top

    def capture(count):
        assert len(positions) == count
        begin = time.monotonic_ns()
        shot = screen.get_image(0, top, width, height, X.ZPixmap, 0xFFFFFFFF)
        end = time.monotonic_ns()
        if shot.depth != 24 or len(shot.data) != width * height * 4:
            raise RuntimeError("The timing display needs 24-bit color.")
        data = Image.frombytes(
            "RGB", (width, height), shot.data, "raw", "BGRX"
        ).tobytes()
        masks = [
            tuple(
                timing["ink"](data, width * 3, x, y - top + row * STEP)
                for row in (0, 1)
            )
            for x, y in positions
        ]
        return end, (end - begin) // 1000, masks

    return capture


def key(name):
    checked("xdotool", "key", "--clearmodifiers", "--delay", "0", name)


def finder(text):
    key("ctrl+t")
    time.sleep(0.12)
    checked("xdotool", "type", "--delay", "8", text)
    time.sleep(0.08)


def enter():
    key("Return")


def launch(root, start, env, args):
    profiles, relay = browser_relay(
        root, start, args.clients, args.rtt_ms, bool(args.resume or args.upload), True, args.direct_tls
    )
    # Copy only the fresh local relay's first identity into the prefix.
    identity = "peer-1.mellow.json"
    shutil.copyfile(profiles / identity, root / "wine/drive_c" / identity)
    win = start(
        "peer-1",
        "wine",
        wine["APP"],
        "--data",
        r"C:\Profile1",
        "--profile",
        "C:\\" + identity,
        env=env,
    )
    windows = [new_window([], win)]
    desktops = 3 if args.handoff else args.clients
    for i in range(2, desktops + 1):
        # The handoff's third desktop has no Gecko helper. Nothing else differs.
        missing = args.handoff == "usual" and i == 3
        child = start(
            f"peer-{i}",
            BIN / "mellow-desktop",
            "--data",
            root / f"store-{i}",
            "--profile",
            profiles / f"peer-{i}.mellow.json",
            env=dict(os.environ, MELLOW_GECKO=str(root / "no-gecko")) if missing else None,
        )
        windows.append(new_window(windows, child))
    return windows, relay


def recognize(frame, scale, mode):
    width, height = frame.width * scale, frame.height * scale
    pixels = frame.resize((width, height)).tobytes()
    return sp.run(
        ["tesseract", "stdin", "stdout", "--psm", str(mode)],
        input=f"P6\n{width} {height}\n255\n".encode() + pixels,
        capture_output=True,
        check=True,
        timeout=6,
    ).stdout.decode()


def has_input_focus(screen, active, key_id):
    # Wine can be active in Openbox while another window still receives keys.
    current = screen.get_full_property(active, X.AnyPropertyType)
    if not current or current.value[0] != int(key_id):
        return False
    focus = sp.run(
        ["xdotool", "getwindowfocus"], capture_output=True, check=False, timeout=4
    )
    return focus.returncode == 0 and focus.stdout.strip() == key_id.encode("ascii")


def tab_labels(connection, key_id):
    """Read the first two sidebar rows without focusing the window."""
    screen = connection.screen().root
    window = connection.create_resource_object("window", int(key_id))
    at = screen.translate_coords(window, 0, 0)
    width, height = 168, 2 * STEP
    shot = screen.get_image(
        at.x + 31, at.y + timing["START"] - 6, width, height, X.ZPixmap, 0xFFFFFFFF
    )
    frame = Image.frombytes("RGB", (width, height), shot.data, "raw", "BGRX")
    return recognize(frame, 4, 6)


def engine_panel(connection, key_id):
    """Open the active tab's engine menu, read its heading and close it unchanged."""
    # A menu opened from the keyboard appears at the pointer. Keep it over
    # the plain test page, clear of the sidebar's text.
    x, y = 300, 90
    checked("xdotool", "mousemove", "--window", key_id, str(x), str(y))
    time.sleep(0.15)
    key("ctrl+e")
    time.sleep(0.25)
    screen = connection.screen().root
    window = connection.create_resource_object("window", int(key_id))
    at = screen.translate_coords(window, 0, 0)
    width, height = 300, 170
    shot = screen.get_image(
        at.x + x - 10, at.y + y - 10, width, height, X.ZPixmap, 0xFFFFFFFF
    )
    # Only Escape: Return would write the highlighted preference.
    key("Escape")
    time.sleep(0.15)
    frame = Image.frombytes("RGB", (width, height), shot.data, "raw", "BGRX")
    return recognize(frame, 4, 6)


def parse_replies(words, revision, count):
    # Match the entire heading. The instructions below it also mention replies.
    line = re.sub(r"\s+", "", words.lower())
    match = re.search(
        rf"revision{revision}\D{count}of{count}replied\Dslowest([0-9]+)ms", line
    )
    return int(match[1]) if match else None


def check_replies(trace, screen, positions, focus, metadata):
    """Use each window as author. Read only the test display, never the relay logs."""
    def read(index, mode):
        x, y = positions[index]
        region = screen.get_image(
            x, y - timing["START"], WIDTH, HEIGHT, X.ZPixmap, 0xFFFFFFFF
        )
        frame = Image.frombytes("RGB", (WIDTH, HEIGHT), region.data, "raw", "BGRX")
        # Windows can render both 1s in "1 of 1" very close to the middle
        # dots. Retry on the enlarged menu instead of guessing at digits.
        scale = 2
        if mode == 6:
            frame = frame.crop((WIDTH - 400, HEIGHT - 350, WIDTH - 10, HEIGHT - 126))
            scale = 4
        return recognize(frame, scale, mode)

    def menu(i):
        focus(i)
        finder("> check sync timing")
        enter()
        time.sleep(0.25)

    count = len(positions)
    for i in range(count):
        menu(i)
        enter()
        time.sleep(0.2)
        wait_for(lambda n=i: "sync check" in read(n, 11).lower())
    records = []
    for i in range(count):
        focus(i)
        key("ctrl+n")
        time.sleep(0.16)
        checked("xdotool", "type", "--delay", "10", f"Trail {i + 1}")
        enter()
        time.sleep(0.2)
        menu(i)

        def result(n=i):
            return next(
                (
                    ms for mode in (11, 6)
                    if (ms := parse_replies(read(n, mode), n + 1, count - 1))
                ),
                None,
            )

        ms = wait_for(result, seconds=15)
        record = dict(
            metadata, sender=i + 1, revision=i + 1, replies=count - 1, slowest_reply_ms=ms
        )
        trace.write(json.dumps(record) + "\n")
        trace.flush()
        records.append(record)
        key("Escape")
        time.sleep(0.1)
    return records


def trial(root, args, trace, traffic):
    with window_session(root, keyring=True) as start:
        os.environ.update(
            XDG_SESSION_TYPE="x11",
            XDG_CURRENT_DESKTOP="Openbox",
            GPUI_X11_SCALE_FACTOR="1",
        )
        start_x(root, start, False, args.clients * SLOT, 900)
        with (
            wine["prepare"](None, args.archive.resolve(), root, 1) as env,
            closing(display.Display()) as connection,
            timing["site"]() as article,
            ExitStack() as observations,
        ):
            windows, relay = launch(root, start, env, args)

            active = connection.intern_atom("_NET_ACTIVE_WINDOW")
            screen = connection.screen().root

            def focus(n):
                # Openbox can deny a focus request while the engine that
                # created the previous page is still mapping a window.
                for _ in range(20):
                    checked("xdotool", "windowactivate", windows[n])
                    time.sleep(0.12)
                    if has_input_focus(screen, active, windows[n]):
                        return
                raise RuntimeError(
                    "Could not activate a test window.",
                    n,
                    windows,
                    checked("xprop", "-root", "_NET_CLIENT_LIST", "_NET_ACTIVE_WINDOW"),
                )

            def window_name(n):
                return checked("xdotool", "getwindowname", windows[n]).decode().strip()

            def title(n, text):
                return window_name(n) == text

            time.sleep(0.75 + (args.rtt_ms or 0) * 0.004)
            if args.handoff:
                from handoff_test import exercise

                def panel(n):
                    return engine_panel(connection, windows[n])

                def sidebar(n):
                    return tab_labels(connection, windows[n])

                return exercise(
                    root, article, focus, window_name, key, finder, trace, panel, sidebar,
                    rotated=args.handoff == "rotated",
                )
            if args.engine == "Gecko":
                focus(0)
                finder("> default engine")
                for name in ("Return", "Down", "Down", "Return"):
                    key(name)
                    time.sleep(0.13)
                time.sleep(0.6 + (args.rtt_ms or 0) * 0.003)
            positions = locations(connection, windows)
            sample = sampler(connection, positions)
            initial = sample(args.clients)[2]
            templates = [first for first, _ in initial]
            if min(map(len, templates)) < 75 or not all(
                timing["visible"](template, pair, False)
                for template, pair in zip(templates, initial, strict=True)
            ):
                raise RuntimeError(
                    "Could not calibrate the empty browser sidebars.",
                    [(len(a), len(b)) for a, b in initial],
                )

            def position(n):
                x, y = positions[n]
                checked("xdotool", "mousemove", str(x + 74), str(y + 11))

            metadata = dict(
                timing["link_parameters"](args.rtt_ms), windows_under_wine=1
            )
            if args.direct_tls:
                metadata["direct_tls"] = True
            observations.enter_context(
                timing["observe_traffic"](
                    relay, root, traffic, args.clients, args.rtt_ms,
                    author=bool(args.resume or args.upload),
                )
            )
            if args.check_replies:
                return check_replies(trace, screen, positions, focus, metadata)
            if args.upload:
                return timing["upload_trials"](
                    root, relay, templates, args.upload, trace, metadata, sample
                )
            if args.resume:
                return timing["resume_trials"](
                    root,
                    relay,
                    focus,
                    templates,
                    args.resume,
                    trace,
                    metadata,
                    finder=finder,
                    enter=enter,
                    sample=sample,
                )
            return timing["pair_trials"](
                trace,
                args.pairs,
                templates,
                focus,
                title,
                article,
                dict(metadata, engine=args.engine),
                finder=finder,
                enter=enter,
                sample=sample,
                destination=destination,
                position=position,
                middle=lambda: checked("xdotool", "mousedown", "2", "mouseup", "2"),
                toggle=(lambda: key("ctrl+b")) if args.hidden else None,
            )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--clients", choices=[2, 5], type=int, default=2)
    workload = parser.add_mutually_exclusive_group()
    workload.add_argument("--pairs", type=int, default=10)
    workload.add_argument(
        "--hidden", type=int, metavar="PAIRS",
        help="Hide a sidebar, then reveal it one second after each edit",
    )
    workload.add_argument(
        "--check-replies", action="store_true", help="Read each sidebar timing result"
    )
    workload.add_argument(
        "--handoff", action="store_const", const="usual",
        help="Run the five-client handoff with Kotlin and Swift peers",
    )
    workload.add_argument(
        "--handoff-rotated", dest="handoff", action="store_const", const="rotated",
        help="Swift opens the tab, Windows moves it, then one Linux window renames it and the other closes it",
    )
    workload.add_argument("--resume", type=int)
    workload.add_argument("--upload", type=int)
    parser.add_argument("--engine", choices=["Chromium", "Gecko"])
    parser.add_argument("--rtt-ms", type=int)
    parser.add_argument("--direct-tls", action="store_true")
    parser.add_argument("--trace", type=Path, required=True)
    args = parser.parse_args()
    if args.handoff:
        args.clients = 5
    sync_only = args.resume is not None or args.upload is not None or args.check_replies or args.handoff
    if sync_only and args.engine is not None:
        parser.error("Use --engine with --pairs or --hidden.")
    if not sync_only and args.engine is None:
        args.engine = "Chromium"
    if args.resume is not None and not 1 <= args.resume <= 1000:
        parser.error("Choose between 1 and 1,000 resume trials.")
    if args.upload is not None and not 1 <= args.upload <= 1000:
        parser.error("Choose between 1 and 1,000 upload trials.")
    if args.hidden is not None:
        args.pairs = args.hidden
    if not 1 <= args.pairs <= 10000:
        parser.error("Choose between 1 and 10,000 open/close pairs.")
    if args.rtt_ms is not None and not 1 <= args.rtt_ms <= 2000:
        parser.error("Choose a simulated round trip between 1 and 2,000 ms.")
    with (
        args.trace.open("x") as trace,
        tempfile.TemporaryDirectory(prefix="mx-") as directory,
    ):
        traffic = {}
        rows = trial(Path(directory).resolve(), args, trace, traffic)
    if args.check_replies or args.handoff:
        print(json.dumps({"clients": args.clients, "readings": rows}, indent=2))
        return
    describe = timing["describe"]
    field = "resume_us" if args.resume else "remote_us"
    peer = "receiver" if args.resume else "sender"
    if args.upload:
        field, peer = "upload_us", "receiver"
    if args.hidden:
        field, peer = "reveal_us", "receiver"
    result = {
        "clients": args.clients,
        "engine": args.engine,
        "rtt_ms": args.rtt_ms,
        "direct_tls": args.direct_tls,
        "measurement": field,
        "grouped_by": peer,
        "traffic": traffic,
        "overall": describe(rows, field),
    }
    if args.hidden:
        result["hidden"] = describe(rows, "hidden_us")
    for label, windows in (("Windows_Wine", True), ("Linux", False)):
        if args.upload:
            # One author outside the measured windows. Report the slowest
            # visible receiver per platform on each upload.
            subset = [
                {field: times[0] if windows else max(times[1:])}
                for times in (row["presented_us"] for row in rows)
            ]
        else:
            subset = [row for row in rows if (row[peer] == 1) == windows]
        if subset:
            result[label] = describe(subset, field)
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
