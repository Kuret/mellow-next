#!/usr/bin/env python3
"""Measure a real browser command through visible sidebar pixels on every peer."""

import argparse
import json
import math
import os
import resource
import signal
import socket
import subprocess as sp
import tempfile
import threading
import time
from contextlib import ExitStack, contextmanager, nullcontext
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from types import SimpleNamespace
from urllib.parse import urlsplit

from browser_stages import stage_capture
from wayland_test import (
    BIN,
    ROOT,
    arrange_row,
    browser_display,
    checked,
    focus_window,
    gecko_executable,
    has_pointer,
    renderer_children,
    suspended,
    test_directory_prefix,
    wait_for,
    windows,
)

APP = "app.mellownext"
WIDTH = 940
HEIGHT = 760
START = 126
STEP = 36
ROWS = 23
MASK_STRIDE = 256
TIMEOUT_US = 5_000_000
WAKE_STABLE_US = 100_000
ASLEEP_S = 3  # The browser treats a gap of over two seconds as a wake.


@contextmanager
def site(*, mixed=False, arrived=None, recoveries=None):
    loads = []
    arrived = [] if arrived is None else arrived
    recoveries = {} if recoveries is None else recoveries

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
            at = time.monotonic_ns()
            arrived.append(at)
            loads.append((number, actual))
            recovery = recoveries.get(self.path)
            color = recovery.serve(at, actual) if recovery else "4476ab"
            label = f"{number % 100:02d}" if mixed else str(number)
            body = f"<!doctype html><title>Trail {label}</title><body bgcolor='#{color}'>Trail {number}".encode()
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


def ink(rgb, stride, x, y, columns=100):
    # Compare glyph strokes, not the fill. Hover, focus and selection can
    # change the background of an otherwise identical row.
    mask = set()
    for line in range(ROWS):
        base = (y + line) * stride + x * 3 + 1
        color = rgb[base + 14 * 3]
        for col, value in enumerate(rgb[base + 20 * 3 : base + columns * 3 : 3], 20):
            if abs(value - color) > 38:
                mask.add(line * MASK_STRIDE + col)
    return mask


def capture(count, first=0, rows=2, columns=100, watch=None):
    # All windows are sampled together, on the same display and clock.
    width = count * WIDTH
    height = (rows - 1) * STEP + ROWS
    top = START + first * STEP
    begin = time.monotonic_ns()
    ppm = checked("grim", "-g", f"0,{top} {width}x{height}", "-t", "ppm", "-")
    captured = time.monotonic_ns()
    magic, size, maximum, rgb = ppm.split(b"\n", 3)
    if (magic, size, maximum, len(rgb)) != (
        b"P6",
        f"{width} {height}".encode(),
        b"255",
        width * height * 3,
    ):
        raise RuntimeError("Unexpected capture format or scale.")
    if watch is not None:
        # Reuse this frame. An extra capture would slow down the edit.
        watch(begin, captured, rgb, width * 3)
    samples = [
        tuple(ink(rgb, width * 3, x, row * STEP, columns) for row in range(rows))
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


def measure_action(
    trace, number, source, kind, templates, send, metadata, *,
    sample=None, finish=None, stages=None
):
    def read():
        end, cost, frame = (sample or capture)(len(templates))
        return (
            end,
            cost,
            [
                visible(template, sample, kind == "open")
                for template, sample in zip(templates, frame, strict=True)
            ],
        )

    return measure_visible(
        trace, number, source, kind, len(templates), send, metadata, read, finish, stages=stages
    )


def route_control(profiles, count):
    peer = json.loads((profiles / "peer-1.mellow.json").read_bytes())
    endpoint = urlsplit(peer["endpoint"])
    if endpoint.hostname != "127.0.0.1" or not endpoint.port:
        raise RuntimeError("The handoff test needs a local relay.")
    port = endpoint.port

    def change(action):
        with socket.socket(socket.AF_UNIX) as control:
            control.settimeout(4)
            control.connect("/results/route.sock")
            control.sendall(f"{action} {port} {count}\n".encode("ascii"))
            if control.recv(2, socket.MSG_WAITALL) != b"ok":
                raise RuntimeError("The test network did not confirm the change.")

    return change


def handoff_action(trace, number, source, kind, templates, send, metadata, *, sample, route):
    count = len(templates)
    route("hold")
    send()
    time.sleep(0.33)
    # The sender has saved a visible edit while every receiver is stale.
    # No manual pause, resume, or close is sent to any sync client.
    before = sample(count)[2]
    if not prepared(templates, before, source, kind == "close"):
        raise RuntimeError("The edit must be visible only on the sending window before handoff.")
    result = measure_action(
        trace, number, source, kind, templates, lambda: route("change"),
        dict(metadata, handoff=True), sample=sample,
    )
    route("restore")
    # Let queued title updates drain and the desktop debounce interval expire.
    time.sleep(0.65)
    return result


def measure_visible(
    trace, number, source, kind, count, send, metadata, read, finish=None, *,
    stages=None, helper=None
):
    observations = [None] * count
    samples = 0
    captured_us = 0
    start = time.monotonic_ns()
    send()
    while True:
        if helper is not None:
            # Check first, so anything seen here predates the capture.
            helper.check()
        end, cost, frame = read()
        elapsed = (end - start) // 1000
        captured_us = max(captured_us, cost)
        samples += 1
        for i, shown in enumerate(frame):
            if shown:
                if observations[i] is None:
                    observations[i] = elapsed
            else:
                observations[i] = None
        if None not in observations or elapsed >= TIMEOUT_US:
            break
    record = {
        **metadata,
        "action": number,
        "kind": kind,
        "clients": count,
        "presented_us": observations,
        "elapsed_us": elapsed,
        "samples": samples,
        "slowest_capture_us": captured_us,
        "timeout": None in observations,
    }
    if "queued" in metadata:
        record.update(upload_us=elapsed if not record["timeout"] else None)
    elif "missed" in metadata:
        record.update(receiver=source + 1, resume_us=observations[source])
    else:
        record.update(
            sender=source + 1,
            sender_us=observations[source],
            remote_us=max(v for i, v in enumerate(observations) if i != source)
            if None not in observations
            else None,
        )
    if helper is not None:
        record.update(helper.report(start, end))
    if finish is not None and not record["timeout"]:
        record.update(finish())
    if stages is not None and not record["timeout"]:
        try:
            stages.observe(record, start, end)
        except ValueError as error:
            record["stage_error"] = str(error)
    trace.write(json.dumps(record) + "\n")
    trace.flush()
    if record["timeout"]:
        raise TimeoutError(record)
    if "stage_error" in record:
        raise ValueError(record["stage_error"])
    return record


def control(pointer, cmd):
    if pointer.poll() is not None:
        raise RuntimeError("Private pointer stopped.")
    pointer.stdin.write((cmd + "\n").encode())
    pointer.stdin.flush()


def prepared(templates, samples, receiver, opening):
    # A stale observer or a browser that never actually went offline
    # invalidates the run. There is no pre-existing success to time.
    return all(
        visible(template, sample, opening if i != receiver else not opening)
        for i, (template, sample) in enumerate(zip(templates, samples, strict=True))
    )


def link_parameters(rtt_ms):
    fields = {"rtt_ms": rtt_ms}
    if os.environ.get("MELLOW_TEST_NETEM") == "1":
        fields["netem"] = True
    elif os.environ.get("MELLOW_TEST_NETEM") == "shared":
        fields.update(shared_mbit_s=10, delay_ms=45)
    return fields


def resume_receiver(i, count):
    # The change alternates between an open and a close. Rotate an even
    # number of peers after each round so every peer sees both changes.
    return (i + (i // count if count % 2 == 0 else 0)) % count


def relay_signal(root, author, expected, seconds=10):
    def reported():
        if author.poll() is not None:
            raise RuntimeError("The test relay stopped during the sync trial.")
        lines = (root / "relay").read_bytes().splitlines()
        return lines if expected in lines else None

    return wait_for(reported, seconds=seconds)


def upload_trials(root, author, templates, rounds, trace, metadata, sample):
    count = len(templates)
    relay_signal(root, author, b"Ready")
    results = []
    through = metadata["folder_tabs"] + 2 if "folder_tabs" in metadata else 0

    def reconnect():
        author.stdin.write(b"reconnect\n")
        author.stdin.flush()

    def confirmation():
        lines = relay_signal(root, author, f"Applied {through}".encode())
        for line in reversed(lines):
            if line.startswith(f"Upload {through} ".encode()):
                return json.loads(line.split(b" ", 2)[2])
        raise RuntimeError("The test relay did not report the upload times.")

    for i in range(rounds):
        opening = i % 2 == 0
        author.stdin.write(b"queue\n")
        author.stdin.flush()
        through += 200
        relay_signal(root, author, f"Queued {through}".encode(), seconds=25)
        before = sample(count)[2]
        if not all(
            visible(label, row, not opening)
            for label, row in zip(templates, before, strict=True)
        ):
            raise RuntimeError("A sidebar changed before the author reconnected.")
        record = measure_action(
            trace, i + 1, None, "open" if opening else "close", templates,
            reconnect, dict(metadata, queued=200, through=through), sample=sample,
            finish=confirmation,
        )
        results.append(record)
    return results


def resume_trials(
    root, author, focus, templates, rounds, trace, metadata, *, finder, enter, sample
):
    count = len(templates)
    relay_signal(root, author, b"Ready")
    results = []
    for i in range(rounds):
        receiver = resume_receiver(i, count)
        opening = i % 2 == 0
        focus(receiver)
        finder("> work offline")
        enter()
        time.sleep(0.2)
        author.stdin.write(b"batch\n")
        author.stdin.flush()
        target = (i + 1) * 200
        if metadata.get("folder_tabs"):
            target += metadata["folder_tabs"] + 2
        relay_signal(root, author, f"Applied {target}".encode(), seconds=25)

        def precondition(receiver=receiver, opening=opening):
            return prepared(templates, sample(count)[2], receiver, opening)

        wait_for(precondition, seconds=5)
        finder("> resume sync")
        record = measure_action(
            trace,
            i + 1,
            receiver,
            "open" if opening else "close",
            templates,
            enter,
            dict(metadata, missed=200, through=target),
            sample=sample,
        )
        results.append(record)
    return results


def process_stopped(pid):
    state = Path(f"/proc/{pid}/stat").read_bytes().rsplit(b") ", 1)[1]
    return state.startswith(b"T ")


def live_connections(pid):
    """Count established IPv4 connections in one process, without its helpers."""
    owned = set()
    for entry in Path(f"/proc/{pid}/fd").iterdir():
        try:
            target = os.readlink(entry)
        except FileNotFoundError:
            continue
        if target.startswith("socket:["):
            owned.add(target[8:-1])
    rows = Path(f"/proc/{pid}/net/tcp").read_text().splitlines()[1:]
    return sum(row[3] == "01" and row[9] in owned for row in map(str.split, rows))


def wake_action(trace, number, receiver, kind, templates, send, metadata, *, sample, start):
    """Classify the first sidebar capture after a wake, then wait for the missed edits.

    These are captures of the test display. They do not time when the
    model received the edits, and a capture can miss an earlier frame.
    """
    opened = kind == "open"
    first = state = caught_up = None
    samples = captured_us = 0
    stable_since = None
    send()
    while True:
        end, cost, frame = sample(len(templates))
        elapsed = (end - start) // 1000
        samples += 1
        captured_us = max(captured_us, cost)
        row = frame[receiver]
        if not collapsed(row):
            current = visible(templates[receiver], row, opened)
            local = visible(templates[receiver], row, not opened)
            if first is None:
                first = elapsed
                state = "caught_up" if current else "local" if local else "unreadable"
            if current:
                if stable_since is None:
                    stable_since = elapsed
                if elapsed - stable_since >= WAKE_STABLE_US:
                    caught_up = stable_since
                    break
            elif local:
                stable_since = None
            else:
                break
        elif first is not None:
            # The sidebar disappeared again before it caught up.
            break
        if elapsed >= TIMEOUT_US:
            break
    behind = [
        i + 1 for i, row in enumerate(frame)
        if i != receiver and not visible(templates[i], row, opened)
    ]
    record = {
        **metadata,
        "action": number,
        "kind": kind,
        "clients": len(templates),
        "receiver": receiver + 1,
        "first_visible_us": first,
        "first_visible": state,
        "caught_up_us": caught_up,
        "samples": samples,
        "slowest_capture_us": captured_us,
        "timeout": elapsed >= TIMEOUT_US and caught_up is None,
        "other_windows_behind": behind,
    }
    trace.write(json.dumps(record) + "\n")
    trace.flush()
    if caught_up is None or behind:
        raise RuntimeError("The sidebar did not catch up with the missed edits.", record)
    return record


def wake_first_counts(rows):
    return {
        "first_visible_local": sum(r["first_visible"] == "local" for r in rows),
        "first_visible_caught_up": sum(r["first_visible"] == "caught_up" for r in rows),
    }


def wake_trials(
    root, author, focus, processes, templates, rounds, trace, metadata, *,
    finder, enter, toggle, wake, sample
):
    """Stop one browser while it misses 200 edits, then continue the same process."""
    count = len(templates)
    relay_signal(root, author, b"Ready")
    results = []
    for i in range(rounds):
        receiver = resume_receiver(i, count)
        opening = i % 2 == 0
        process = processes[receiver]
        focus(receiver)
        # Without this check, finding no connection later would prove nothing.
        if not live_connections(process.pid):
            raise RuntimeError("The browser has no relay connection to close.")
        finder("> work offline")
        enter()
        wait_for(lambda pid=process.pid: not live_connections(pid))
        toggle()
        wait_for(lambda n=receiver: collapsed(sample(count)[2][n]))
        # Leave the command ready, so that one key can reconnect on waking.
        finder("> resume sync")

        def others_current(receiver=receiver, opening=opening):
            frame = sample(count)[2]
            return collapsed(frame[receiver]) and all(
                visible(templates[n], row, opening)
                for n, row in enumerate(frame) if n != receiver
            )

        target = (i + 1) * 200
        if metadata.get("folder_tabs"):
            target += metadata["folder_tabs"] + 2
        binary = Path(f"/proc/{process.pid}/exe").resolve(strict=True)
        parent = SimpleNamespace(pid=os.getpid())
        with suspended(parent, binary, process.pid):
            wait_for(lambda pid=process.pid: process_stopped(pid))
            asleep = time.monotonic_ns()
            # With a live socket, the kernel would receive the edits for it.
            if live_connections(process.pid):
                raise RuntimeError("The browser reconnected before it was suspended.")
            author.stdin.write(b"batch\n")
            author.stdin.flush()
            relay_signal(root, author, f"Applied {target}".encode(), seconds=25)
            wait_for(others_current, seconds=5)
            time.sleep(max(0, ASLEEP_S - (time.monotonic_ns() - asleep) / 1e9))
            if not process_stopped(process.pid) or live_connections(process.pid):
                raise RuntimeError("The browser did not stay suspended and offline.")
            start = time.monotonic_ns()
        record = wake_action(
            trace, i + 1, receiver, "open" if opening else "close", templates, wake,
            dict(metadata, missed=200, through=target, suspended_us=(start - asleep) // 1000),
            sample=sample, start=start,
        )
        if process.poll() is not None:
            raise RuntimeError("The browser exited during the wake trial.")
        results.append(record)
    return results


def mixed_state(template, rows, expected):
    # The first two rows are fixed folders. In the next three, look for
    # every expected tab in order, then New tab, then empty space. Use
    # the icon position to distinguish the root from the nested folder.
    if not template or len(rows) != 3 or len(expected) > 2:
        return False
    label = {v for v in rows[len(expected)] if v % MASK_STRIDE < 100}
    if len(template.symmetric_difference(label)) > len(template) // 5:
        return False
    if any(len(row) >= 10 for row in rows[len(expected) + 1 :]):
        return False
    for mask, item in zip(rows, expected):
        positions = [v % MASK_STRIDE for v in mask]
        name = item.removeprefix("split ").removeprefix("nested ")
        start = 72 if name != item else 44
        if not positions or not start - 24 <= min(positions) <= start - 12:
            return False
        # Both split rows must show the glyph. Exclude the close button,
        # which is only visible on the selected row or under the pointer.
        badge = sum(173 <= x < 188 for x in positions)
        if 4 < badge < 12 or (badge >= 12) != item.startswith("split "):
            return False
        text = [x - start for x in positions if start <= x < 168]
        if len(text) < 30:
            return False
        # The test names have distinct widths. A URL may appear before
        # the page title on an open. Require the expected width for a
        # rename and for every later movement of either row.
        if name != "open":
            lo, hi = {"Summit trail": (61, 82), "Bay": (15, 29), "Trail": (31, 59)}[
                name
            ]
            if not lo <= max(text) <= hi:
                return False
    return True


def page_helper(engine):
    if engine == "Gecko":
        executable = gecko_executable(Path(os.environ.get("MELLOW_GECKO", BIN / "gecko/firefox")))
    else:
        executable = Path(os.getenv("MELLOW_CEF_UBO") or os.environ["MELLOW_CEF_OSR"])
    return executable.resolve(strict=True)


@contextmanager
def stall_renderer(process, engine, hold):
    """Suspend only a page helper launched by this test browser."""
    binary = page_helper(engine)
    children = renderer_children(process, binary)
    if len(children) != 1:
        raise RuntimeError("Expected one page helper for both pages.", engine, len(children))
    pid = children.pop()

    def stopped():
        state = Path(f"/proc/{pid}/stat").read_bytes().rsplit(b") ", 1)[1]
        return state.startswith(b"T ")

    with suspended(process, binary, pid):
        wait_for(stopped)
        if hold:
            time.sleep(hold)
        if not stopped():
            raise RuntimeError("The page helper resumed early.")
        yield
        # The last close can retire the entire profile. The signal guard
        # still owns the original pidfd and cannot resume a replacement.
        if pid in renderer_children(process, binary) and not stopped():
            raise RuntimeError("The page helper resumed before the round ended.")


class HelperRestart:
    """Kill one test browser's page helper, then watch its replacement start.

    Times come from checks between captures, so the end of an exit is an
    upper bound. A start counts from the first check that finds the new
    process until the test site receives its page request. It leaves out the
    launch before that check and the first paint after the request.
    """

    def __init__(self, process, engine, root, arrived):
        self.process = process
        self.root = root.resolve(strict=True)
        self.arrived = arrived
        self.binary = page_helper(engine)
        self.killed = self.gone = self.asked = self.new = self.seen = None
        self.old = self.owned(self.children())

    def children(self):
        # Until we reap the browser, no other process can take its PID.
        if self.process.poll() is not None:
            raise RuntimeError("The test browser exited.")
        return renderer_children(self.process, self.binary)

    def owned(self, children):
        if len(children) != 1:
            raise RuntimeError("Expected one page helper.", len(children))
        (pid,) = children
        # Mellow starts each helper in its own temporary directory, which
        # window_session keeps inside this run's private tree.
        home = Path(f"/proc/{pid}/cwd").resolve(strict=True)
        if self.root not in home.parents:
            raise RuntimeError("The page helper runs outside the test directory.")
        return pid

    def crash(self):
        if self.killed is not None:
            raise RuntimeError("This page helper was already killed.")
        with suspended(self.process, self.binary, self.old) as fd:
            # The pidfd now pins the process. Repeat both ownership checks.
            if self.owned(self.children()) != self.old:
                raise RuntimeError("The page helper was replaced before the kill.")
            self.killed = time.monotonic_ns()
            signal.pidfd_send_signal(fd, signal.SIGKILL)

    def relaunch(self, reload):
        if self.gone is None:
            raise RuntimeError("The old page helper is still running.")
        self.requests = len(self.arrived)
        self.asked = time.monotonic_ns()
        reload()

    def check(self):
        children = self.children()
        now = time.monotonic_ns()
        if self.new is not None:
            if children != {self.new}:
                raise RuntimeError("The new page helper did not keep running.")
        elif self.asked is not None:
            if children:
                self.new, self.seen = self.owned(children), now
        elif children - {self.old}:
            raise RuntimeError("A page helper started before the reload.")
        elif self.gone is None and not children:
            if self.killed is None:
                raise RuntimeError("The page helper exited before the kill.")
            self.gone = now
        return self.gone

    def report(self, start, end):
        def since(at):
            return None if at is None or at > end else (at - start) // 1000

        if self.asked is None:
            begin, until = self.killed, self.gone
            fields = {"helper": "exit", "killed_us": since(begin), "gone_us": since(until)}
        else:
            begin = self.seen
            until = self.arrived[self.requests] if len(self.arrived) > self.requests else None
            fields = {
                "helper": "start",
                "reload_us": since(self.asked),
                "seen_us": since(begin),
                "requested_us": since(until),
            }
        overlap = 0
        if begin is not None:
            overlap = max(0, min(end, until or end) - max(start, begin)) // 1000
        return dict(fields, overlap_us=overlap)


def seeded_view(template, rows):
    # The archive and the final folder are both visible exactly when
    # every edit has arrived and the large folder has been collapsed.
    return (
        len(rows) == 4
        and min(map(len, rows[:2])) > 50
        and visible(template, rows[2:], False)
    )


def seed_folder(root, relay, pointer, focus, templates, tabs, detach):
    count = len(templates)
    start = time.monotonic()

    relay_signal(root, relay, b"Ready")
    relay.stdin.write(f"folder {tabs}\n".encode())
    relay.stdin.flush()
    relay_signal(root, relay, f"Seeded {tabs + 2}".encode(), seconds=185)
    for i, template in enumerate(templates):
        # Wait for one folder and at least two children before folding.
        wait_for(
            lambda index=i: min(map(len, capture(count, rows=3)[2][index])) > 50,
            seconds=60,
        )
        focus(i)
        control(pointer, f"move {i * WIDTH + 74} 137 {WIDTH * count} {HEIGHT}")
        time.sleep(0.08)
        control(pointer, "press")
        time.sleep(0.05)
        control(pointer, "release")
        wait_for(
            lambda index=i, label=template: seeded_view(
                label, capture(count, rows=4)[2][index]
            ),
            seconds=60,
        )
    if detach:
        # The author of the fixture must not be another observer of
        # measured UI actions. Resume trials still need it to send edits.
        relay.stdin.write(b"detach\n")
        relay.stdin.flush()
        relay_signal(root, relay, b"Detached")
    return round(time.monotonic() - start, 2)


def split_sample(actor):
    # Stay well away from text, the pointer and the drag ghost. The article
    # has a uniform blue background on both sides of the proposed divider.
    x = actor * WIDTH + 792
    ppm = checked("grim", "-g", f"{x},120 1x500", "-t", "ppm", "-")
    magic, size, maximum, rgb = ppm.split(b"\n", 3)
    if (magic, size, maximum, len(rgb)) != (b"P6", b"1 500", b"255", 1500):
        raise RuntimeError("Unexpected split preview capture size.")
    return tuple(rgb[y * 3 : y * 3 + 3] for y in (45, 196, 335, 479))


def split_ready(colors, preview):
    upper, first, lower, last = colors
    plain = bytes.fromhex("4476ab")
    if upper != first or lower != last:
        return False
    if max(abs(x - y) for x, y in zip(upper, plain, strict=True)) > 2:
        return False
    delta = max(abs(x - y) for x, y in zip(upper, lower, strict=True))
    return delta >= 4 if preview else delta <= 1


def split_stopped(colors):
    # Both panes show an error once their shared helper is gone.
    plain = bytes.fromhex("4476ab")
    return all(max(abs(x - y) for x, y in zip(c, plain, strict=True)) > 2 for c in colors)


def recovery_color(index):
    # Differs from the article and from every other round by more than the
    # tolerance for a page color. There are more colors than --mix allows.
    if not 0 <= index < 2048:
        raise ValueError("Too many rounds for a unique recovery color.")
    return bytes((0x80 + index % 16 * 8, index // 16 % 16 * 8, index // 256 * 8))


class Recovery:
    """Time the crash panel and the reloaded page of one restarted helper.

    The test site gives this reload its own page color, so an old frame
    cannot count as the recovered page. Request times come from the test
    site. Paint times come from screen captures: the end of the first
    capture that shows a change is an upper bound for that change. Captures
    during an edit are the ones the edit already makes.
    """

    LEFT, TOP, WIDTH, HEIGHT = 392, 120, 401, 500
    LINES = 2 * STEP + ROWS

    def __init__(self, path, actor, index, engine, first):
        self.path = path
        self.actor = actor
        self.color = recovery_color(index)
        self.engine = engine
        # The rows an edit capture shares with a capture of this page.
        self.offset = START + first * STEP - self.TOP
        self.frames = []
        self.requests = []
        self.settled = self.asked = self.sent = None
        self.missed = self.painted = None

    def serve(self, at, engine):
        self.requests.append((at, engine))
        return self.color.hex()

    def fresh(self, color):
        return max(abs(x - y) for x, y in zip(color, self.color, strict=True)) <= 2

    def observe(self, begin, end, strip, colors):
        if self.asked is None:
            self.frames.append((begin, end, strip))
        elif self.painted is None:
            # Two samples in one pane must show the new color.
            pairs = zip(colors[::2], colors[1::2], strict=True)
            if any(self.fresh(a) and self.fresh(b) for a, b in pairs):
                self.painted = begin, end
            else:
                self.missed = begin

    def cut(self, rgb, stride, x, top):
        return b"".join(
            rgb[y * stride + x * 3 : y * stride + (x + self.WIDTH) * 3]
            for y in range(top, top + self.LINES)
        )

    def edit_frame(self, begin, end, rgb, stride):
        x = self.actor * WIDTH + self.LEFT
        column = (x + self.WIDTH - 1) * 3
        colors = tuple(rgb[y * stride + column : y * stride + column + 3] for y in (4, 44))
        self.observe(begin, end, self.cut(rgb, stride, x, 0), colors)

    def look(self):
        x = self.actor * WIDTH + self.LEFT
        begin = time.monotonic_ns()
        ppm = checked("grim", "-g", f"{x},{self.TOP} {self.WIDTH}x{self.HEIGHT}", "-t", "ppm", "-")
        end = time.monotonic_ns()
        magic, size, maximum, rgb = ppm.split(b"\n", 3)
        stride = self.WIDTH * 3
        if (magic, size, maximum, len(rgb)) != (
            b"P6", f"{self.WIDTH} {self.HEIGHT}".encode(), b"255", stride * self.HEIGHT
        ):
            raise RuntimeError("Unexpected page capture size.")
        # The same column and heights as split_sample.
        colors = tuple(rgb[(y + 1) * stride - 3 : (y + 1) * stride] for y in (45, 196, 335, 479))
        self.observe(begin, end, self.cut(rgb, stride, 0, self.offset), colors)
        return colors

    def settle(self):
        """Keep the crash panel as it looks just before the reload."""
        colors = self.look()
        if not split_stopped(colors) or any(map(self.fresh, colors)):
            raise RuntimeError("The crash panel changed before the reload.")
        self.settled = self.frames[-1][2]

    def reload(self, recoveries, shortcut):
        if self.settled is None:
            raise RuntimeError("The crash panel was not captured before the reload.")
        if self.path in recoveries:
            raise RuntimeError("This page already has a recovery.")
        self.asked = time.monotonic_ns()
        recoveries[self.path] = self
        shortcut()
        self.sent = time.monotonic_ns()

    def finish(self, seconds=5):
        """Wait until the new color fills the page, outside any edit."""
        until = time.monotonic() + seconds
        while not all(map(self.fresh, colors := self.look())):
            if time.monotonic() > until:
                raise TimeoutError(
                    f"Window {self.actor + 1} never showed the reloaded page.",
                    [c.hex() for c in colors],
                )
            time.sleep(0.01)

    def panel(self):
        """Return the captures around the first match with the crash panel."""
        # An empty pane has at most a 30 px icon. Only wider content, such
        # as the message or its button, identifies the panel.
        stride = self.WIDTH * 3
        pixels = [
            [line[x : x + 3] for x in range(0, stride, 3)]
            for line in (
                self.settled[y * stride : (y + 1) * stride] for y in range(self.LINES)
            )
        ]
        inked = [x for x in range(self.WIDTH) if any(row[x] != row[-1] for row in pixels)]
        if not inked or inked[-1] - inked[0] < 60:
            return None, None
        missed = None
        for begin, end, strip in self.frames:
            if strip == self.settled:
                return missed, end
            missed = begin
        raise RuntimeError("No capture contains the settled crash panel.")

    def report(self, killed):
        if len(self.requests) != 1 or self.requests[0][1] != self.engine:
            raise RuntimeError("Unexpected recovery request.", self.requests)
        requested = self.requests[0][0]
        begin, painted = self.painted
        if not self.asked <= requested <= painted:
            raise RuntimeError("The recovery events are out of order.")

        def since(start, at):
            return None if at is None else (at - start) // 1000

        gone, shown = self.panel()
        self.row = {
            "kind": "recovery",
            "engine": self.engine,
            "path": self.path,
            "restarted_helper_peer": self.actor + 1,
            # The key press falls between zero and shortcut_us.
            "shortcut_us": since(self.asked, self.sent),
            "requested_us": since(self.asked, requested),
            "paint_last_missed_us": since(self.asked, self.missed),
            "paint_seen_by_us": since(self.asked, painted),
            "paint_capture_us": since(begin, painted),
            # From the kill, not from the reload.
            "panel_last_missed_us": since(killed, gone),
            "panel_seen_by_us": since(killed, shown),
        }
        self.frames.clear()
        return self.row


def split_frame(actor, preview):
    start = time.monotonic_ns()
    while True:
        colors = split_sample(actor)
        elapsed = (time.monotonic_ns() - start) // 1000
        if split_ready(colors, preview):
            return elapsed
        if elapsed > TIMEOUT_US:
            state = "lower split preview" if preview else "article"
            raise TimeoutError(
                f"Window {actor + 1} never showed the {state}.",
                [c.hex() for c in colors],
            )
        time.sleep(0.01)


def mixed_trials(
    trace, rounds, templates, focus, title, pointer, articles, metadata,
    stall=None, offset=0, stages=None, restart=None, recoveries=None
):
    count = len(templates)
    base, loads = articles
    expected_loads = []
    results = []

    def move(n, x, y):
        control(pointer, f"move {n * WIDTH + x} {y} {WIDTH * count} {HEIGHT}")

    def enter():
        checked("wtype", "-k", "Return")

    def snapshot(expected, watch=None):
        end, cost, frame = capture(
            count, first=2 + offset, rows=3, columns=188, watch=watch
        )
        return (
            end,
            cost,
            [
                mixed_state(template, rows, expected)
                for template, rows in zip(templates, frame, strict=True)
            ],
        )

    def confirm(*expected):
        wait_for(lambda: all(snapshot(expected)[2]))

    def record(actor, kind, send, *expected, helper=None, watch=None, **extra):
        results.append(
            measure_visible(
                trace,
                len(results) + 1,
                actor,
                kind,
                count,
                send,
                dict(metadata, rows=expected, **paused, **extra),
                lambda: snapshot(expected, watch),
                stages=stages,
                helper=helper,
            )
        )

    def prepare(key, text):
        shortcut = (
            ["-M", "ctrl", "-k", key, "-m", "ctrl"] if key != "F2" else ["-k", key]
        )
        checked("wtype", "-s", "40", *shortcut, "-s", "95", "-d", "4", text, "-s", "65")

    def drag(actor, index, x, y, kind, *expected, helper=None, watch=None):
        focus(actor)
        origin = START + STEP * (2 + offset + index) + 13
        move(actor, 85, origin)
        time.sleep(0.06)
        control(pointer, "press")
        time.sleep(0.04)
        for step in range(1, 9):
            move(actor, 85 + (x - 85) * step // 8, origin + (y - origin) * step // 8)
            time.sleep(0.009)
        extra = {}
        if kind == "split":
            extra["preview_us"] = split_frame(actor, True)
        time.sleep(max(0, 0.07 - extra.get("preview_us", 0) / 1e6))

        def drop():
            # The kill and its ownership checks count toward this edit.
            if helper is not None:
                helper.crash()
            control(pointer, "release")

        record(actor, kind, drop, *expected, helper=helper, watch=watch, **extra)

    def relaunch(actor, helper, recovery):
        wait_for(helper.check, seconds=5)
        wait_for(lambda: split_stopped(recovery.look()), seconds=5)
        focus(actor)
        # The split keeps Bay active, so the next close removes the other tab.
        wait_for(lambda: title(actor, "Bay · Mellow Next"), seconds=5)
        recovery.settle()
        helper.relaunch(
            lambda: recovery.reload(
                recoveries,
                lambda: checked("wtype", "-M", "ctrl", "-k", "r", "-m", "ctrl"),
            )
        )

    focus(0)
    prepare("n", "Routes")
    enter()
    time.sleep(0.18)
    dy = STEP * offset
    move(0, 94, 139 + dy)
    time.sleep(0.08)
    control(pointer, "right")
    time.sleep(0.14)
    checked(
        "wtype",
        "-k",
        "Down",  # New subfolder, after Collapse folder.
        "-k",
        "Return",
        "-s",
        "135",
        "-d",
        "14",
        "Lakes",
        "-s",
        "85",
        "-k",
        "Return",
    )
    confirm()
    for i in range(rounds):
        paused = {}
        author = i % count
        other = (author + 1 + i // count % (count - 1)) % count
        focus(author)
        for j, name in enumerate(("Summit trail", "Bay")):
            number = 2 * i + j + 1
            previous = ["Summit trail"] if j else []
            prepare("t", f"{base}/trail-{number}")
            record(author, "open", enter, *previous, "open")
            wait_for(
                lambda n=author, seq=number: title(
                    n, f"Trail {seq % 100:02d} · Mellow Next"
                ),
                seconds=15,
            )
            expected_loads.append((number, metadata["engine"]))
            if loads != expected_loads:
                raise RuntimeError("Unexpected fetch count or engine.", loads[-5:])
            confirm(*previous, "Trail")
            prepare("F2", name)
            record(author, "rename", enter, *previous, name)

        # A committed title is not proof that the live target has painted.
        split_frame(author, False)
        if stall:
            paused = {"suspended_helper_peer": author + 1}
        with stall(author) if stall else nullcontext():
            # Put both tabs in the same subfolder and reverse their order.
            # Drag Summit trail onto the live Bay page to split it.
            drag(other, 1, 68, 175 + dy, "nest", "nested Bay", "Summit trail")
            drag(author, 1, 68, 175 + dy, "nest", "nested Bay", "nested Summit trail")
            drag(other, 0, 68, 257 + dy, "reorder", "nested Summit trail", "nested Bay")
            helper = restart(author) if restart else None
            watch = None
            if helper:
                paused = {"restarted_helper_peer": author + 1}
                recovery = Recovery(
                    f"/trail-{2 * i + 2}", author, i, metadata["engine"], 2 + offset
                )
                watch = recovery.edit_frame
            drag(
                author, 0, 528, 675, "split", "split Summit trail", "split Bay",
                helper=helper, watch=watch,
            )
            if helper:
                relaunch(author, helper, recovery)

            focus(other)
            move(other, 84, 211 + dy)
            for remaining in [("nested Bay",), ()]:
                time.sleep(0.075)
                record(
                    other, "close", lambda: control(pointer, "middle"), *remaining,
                    helper=helper, watch=watch,
                )
                if helper:
                    # Finish the restart outside the clock. The last close
                    # is an ordinary edit with a live page again.
                    expected_loads.append((2 * i + 2, metadata["engine"]))
                    wait_for(lambda: len(loads) >= len(expected_loads), seconds=15)
                    recovery.finish()
                    trace.write(json.dumps(recovery.report(helper.killed)) + "\n")
                    trace.flush()
                    helper = watch = None
                    paused = {}
            wait_for(lambda n=author: title(n, "Mellow Next"))
    if loads != expected_loads:
        raise RuntimeError("Unexpected page loads.", loads[-5:])
    return results


def traffic_counters(relay, log):
    offset = log.stat().st_size
    relay.stdin.write(b"traffic\n")
    relay.stdin.flush()

    def reply():
        if relay.poll() is not None:
            raise RuntimeError("The test relay stopped before reporting traffic.")
        with log.open("rb") as stream:
            stream.seek(offset)
            for line in stream:
                if line.startswith(b"Traffic ") and line.endswith(b"\n"):
                    _, incoming, outgoing, connections = line.split()
                    return int(incoming), int(outgoing), int(connections)

    return wait_for(reply)


@contextmanager
def observe_traffic(relay, root, stats, browsers, rtt_ms, *, author=False):
    if stats is None:
        yield
        return
    log = root / "relay"
    # Each paired browser connects its history after the sidebar is online.
    # The optional writer in mellow-lab only runs the sidebar client.
    expected = 2 * browsers + int(author)

    def initial_connections():
        sample = traffic_counters(relay, log)
        if sample[2] >= expected:
            return sample

    start_in, start_out, active = wait_for(initial_connections)
    if active != expected:
        raise RuntimeError(
            "Unexpected number of initial sync connections.", active, expected
        )
    yield
    # Leave queued replies and receipts enough time to reach the relay
    # before asking the loopback server for its final byte counts.
    time.sleep(0.35 + (rtt_ms or 0) * 0.003)
    incoming, outgoing, connections = traffic_counters(relay, log)
    if incoming <= start_in or outgoing <= start_out or connections < active:
        raise RuntimeError(
            "The test relay reported incomplete or decreasing traffic counters."
        )
    stats.update(
        to_relay=incoming - start_in,
        from_relay=outgoing - start_out,
        initial_connections=active,
        new_connections=connections - active,
    )


@contextmanager
def observe_failure(loads, path):
    # This scope is inside the disposable Wayland session. Never call
    # a display capture tool during setup or after restoring the desktop.
    try:
        yield
    except Exception as error:
        error.add_note(f"Test page requests: {len(loads)}. Latest: {loads[-5:]}")
        if path is not None:
            try:
                frame = checked("grim", "-t", "png", "-")
                with path.open("xb") as output:
                    output.write(frame)
            except (OSError, sp.SubprocessError) as capture_error:
                error.add_note(f"Could not save the test display capture ({capture_error}).")
        raise


def trial(
    root, count, pairs, trace, engine, rtt_ms, resumes=0, mix=0, traffic=None,
    stall_seconds=None, folder_tabs=0, uploads=0, direct_tls=False, failure_frame=None,
    hidden=False, record_stages=False, wakes=0, restart_renderer=False,
    recoveries=None,
):
    metadata = link_parameters(rtt_ms)
    if direct_tls:
        metadata["direct_tls"] = True
    if engine:
        metadata["engine"] = engine
    author = bool(resumes or wakes or uploads or folder_tabs)
    if stall_seconds is not None:
        metadata["seconds_before_edit"] = stall_seconds
    pointer_binary = ROOT / "target/debug/examples/smoke-pointer"
    arrived = []
    recoveries = {} if recoveries is None else recoveries
    with (
        site(mixed=bool(mix), arrived=arrived, recoveries=recoveries) as (base, loads),
        stage_capture(root, record_stages) as stages,
        browser_display(
            root,
            count,
            WIDTH,
            HEIGHT,
            rtt_ms=rtt_ms,
            author=author,
            traffic=traffic is not None,
            direct_tls=direct_tls,
        ) as (start, profiles, relay),
        observe_failure(loads, failure_frame),
        ExitStack() as observations,
    ):
        pointer = start("pointer", pointer_binary, root, stdin=sp.PIPE)
        wait_for(has_pointer)
        browsers = {}
        for i in range(1, count + 1):
            browser = start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"store-{i}",
                "--profile",
                profiles / f"peer-{i}.mellow.json",
            )
            browsers[browser.pid] = browser
            wait_for(lambda expected=i: len(windows(APP)) == expected, seconds=15)
        arrange_row(APP, count, WIDTH, HEIGHT)
        peers = sorted(windows(APP), key=lambda p: p["rect"]["x"])
        if stages:
            stages.attach(browsers, peers)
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
            focus_window(peers[n]["pid"])

        def title(n, text):
            return any(
                w["pid"] == peers[n]["pid"] and w["name"] == text for w in windows(APP)
            )

        time.sleep(0.65 + (rtt_ms or 0) * 0.004)
        offset = 0
        if folder_tabs:
            initial = capture(count)[2]
            labels = [first for first, _ in initial]
            if not all(
                len(label) >= 75 and visible(label, row, False)
                for label, row in zip(labels, initial, strict=True)
            ):
                raise RuntimeError("Could not calibrate the empty browser sidebars.")
            metadata.update(
                folder_tabs=folder_tabs,
                setup_s=seed_folder(
                    root, relay, pointer, focus, labels, folder_tabs, not (resumes or wakes or uploads)
                ),
            )
            offset = 2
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

        def sample(n):
            return capture(n, first=offset)

        _, _, initial = sample(count)
        templates = [first for first, _ in initial]
        if min(map(len, templates)) < 75 or not all(
            visible(templates[0], row, False) for row in initial
        ):
            raise RuntimeError("Could not calibrate the empty browser sidebars.")
        observations.enter_context(
            observe_traffic(relay, root, traffic, count, rtt_ms, author=author)
        )
        if uploads:
            return upload_trials(root, relay, templates, uploads, trace, metadata, sample)
        if resumes:
            return resume_trials(
                root,
                relay,
                focus,
                templates,
                resumes,
                trace,
                metadata,
                finder=wayland_finder,
                enter=wayland_enter,
                sample=sample,
            )
        if wakes:
            return wake_trials(
                root,
                relay,
                focus,
                [browsers[peer["pid"]] for peer in peers],
                templates,
                wakes,
                trace,
                metadata,
                finder=wayland_finder,
                enter=wayland_enter,
                toggle=wayland_toggle,
                wake=wayland_wake,
                sample=sample,
            )
        if mix:
            def pause(author):
                browser = browsers[peers[author]["pid"]]
                return stall_renderer(browser, engine, stall_seconds)

            def restart(author):
                return HelperRestart(browsers[peers[author]["pid"]], engine, root, arrived)

            return mixed_trials(
                trace, mix, templates, focus, title, pointer, (base, loads), metadata,
                stall=pause if stall_seconds is not None else None,
                restart=restart if restart_renderer else None,
                recoveries=recoveries,
                offset=offset,
                stages=stages,
            )
        return pair_trials(
            trace,
            pairs,
            templates,
            focus,
            title,
            (base, loads),
            metadata,
            finder=wayland_finder,
            enter=wayland_enter,
            sample=sample,
            destination=lambda i, source, count: (
                (source + 1 + i // count % (count - 1)) % count
            ),
            position=lambda closer: control(
                pointer,
                f"move {closer * WIDTH + 74} {137 + STEP * offset} {WIDTH * count} {HEIGHT}",
            ),
            middle=lambda: control(pointer, "middle"),
            toggle=wayland_toggle if hidden else None,
            stages=stages,
            route=route_control(profiles, count) if os.getenv("MELLOW_TEST_HANDOFF") else None,
        )


def wayland_toggle():
    checked("wtype", "-M", "ctrl", "-k", "b", "-m", "ctrl")


def wayland_enter():
    checked("wtype", "-k", "Return")


def wayland_wake():
    # Choose the waiting Resume sync command, then show the sidebar. In the
    # other order, Ctrl+B would dismiss Finder and leave sync offline.
    checked("wtype", "-k", "Return", "-M", "ctrl", "-k", "b", "-m", "ctrl")


def wayland_finder(value):
    checked(
        "wtype",
        "-s",
        "55",
        "-M",
        "ctrl",
        "-k",
        "t",
        "-m",
        "ctrl",
        "-s",
        "90",
        "-d",
        "6",
        value,
        "-s",
        "70",
    )


def collapsed(rows):
    # The test site is solid blue below its title. The empty start page
    # has no text at either tab position.
    return all(len(row) < 10 for row in rows)


def reveal_action(
    trace, number, source, kind, templates, send, metadata, *, sample, hidden, focus, toggle
):
    """Measure the wait before the shortcut separately from the time to the first nonblank capture."""
    count = len(templates)
    opened = kind == "open"
    dispatched = time.monotonic_ns()
    send()
    time.sleep(max(0, 1 - (time.monotonic_ns() - dispatched) / 1e9))
    focus(hidden)
    _, _, before = sample(count)
    if not collapsed(before[hidden]):
        raise RuntimeError("The test sidebar reopened before the shortcut.")
    missing = [
        i + 1 for i, row in enumerate(before)
        if i != hidden and not visible(templates[i], row, opened)
    ]
    start = time.monotonic_ns()
    toggle()
    captures = 0
    while True:
        end, cost, frame = sample(count)
        elapsed = (end - start) // 1000
        captures += 1
        row = frame[hidden]
        if not collapsed(row) or elapsed >= TIMEOUT_US:
            break
    current = visible(templates[hidden], row, opened)
    stale = visible(templates[hidden], row, not opened)
    result = {
        **metadata,
        "action": number,
        "kind": kind,
        "clients": count,
        "sender": source + 1,
        "receiver": hidden + 1,
        "hidden_us": (start - dispatched) // 1000,
        "reveal_us": None if collapsed(row) else elapsed,
        "capture_us": cost,
        "samples": captures,
        "timeout": collapsed(row),
        "first_capture": "current" if current else "stale" if stale else "unreadable",
        "other_windows_behind": missing,
    }
    trace.write(json.dumps(result) + "\n")
    trace.flush()
    if not current or missing:
        raise RuntimeError("A sidebar did not show the current edit during the reveal test.", result)
    return result


def pair_trials(
    trace,
    pairs,
    templates,
    focus,
    title,
    article,
    metadata,
    *,
    finder,
    enter,
    sample,
    destination,
    position,
    middle,
    toggle=None,
    route=None,
    stages=None,
):
    count = len(templates)
    base, loads = article
    engine = metadata["engine"]
    results = []

    def prepare(peer):
        if route is not None:
            return {"route": route}
        if toggle is None:
            return {"stages": stages} if stages else {}
        focus(peer)
        toggle()
        wait_for(lambda: collapsed(sample(count)[2][peer]))
        return {"hidden": peer, "focus": focus, "toggle": toggle}

    measure = handoff_action if route else reveal_action if toggle else measure_action
    for i in range(pairs):
        source = i % count
        closer = destination(i, source, count)
        receiver = prepare(closer)
        focus(source)
        # Prepare the text before starting the timer. The measured
        # command is Enter, including launching the virtual input tool.
        finder(f"{base}/trail-{i + 1}")
        record = measure(
            trace,
            2 * i + 1,
            source,
            "open",
            templates,
            enter,
            metadata,
            sample=sample,
            **receiver,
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
        receiver = prepare(source)
        focus(closer)
        position(closer)
        time.sleep(0.075)
        record = measure(
            trace,
            2 * i + 2,
            closer,
            "close",
            templates,
            middle,
            metadata,
            sample=sample,
            **receiver,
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

    stats = {
        "actions": len(rows),
        "p50_ms": percentile(0.5),
        "p95_ms": percentile(0.95),
        "p99_ms": percentile(0.99),
        "worst_ms": percentile(1),
    }
    # The hidden interval includes an intentional one-second sleep.
    if field != "hidden_us":
        stats["over_100ms"] = sum(v > 100_000 for v in samples)
        stats["second_misses"] = sum(v >= 1_000_000 for v in samples)
    return stats


def suspended_stats(rows):
    stopped = [row for row in rows if "suspended_helper_peer" in row]
    received = [
        {"elapsed_us": r["presented_us"][r["suspended_helper_peer"] - 1]}
        for r in stopped
        if r["sender"] != r["suspended_helper_peer"]
    ]
    return {
        "suspended": describe(stopped, "remote_us"),
        "suspended_receiver": describe(received),
    }


def restart_stats(rows):
    result = {}
    for phase in ("exit", "start"):
        timed = [row for row in rows if row.get("helper") == phase]
        during = [row for row in timed if row["overlap_us"] > 0]
        if not during:
            raise RuntimeError(f"No edit overlapped a page helper during {phase}.")
        own = [
            {"elapsed_us": row["presented_us"][row["restarted_helper_peer"] - 1]}
            for row in during
        ]
        # The exit timer includes the kill before the input is delivered.
        # Only the measurement window is known to overlap the observed exit.
        result["with_kill" if phase == "exit" else "during_start"] = {
            "slowest_peer": describe(during, "remote_us"),
            "restarted_window": describe(own),
            "shortest_overlap_ms": min(row["overlap_us"] for row in during) / 1000,
            "without_overlap": len(timed) - len(during),
        }
    return result


def recovery_stats(rows):
    """Summarize recoveries apart from the edits measured at the same time."""
    seen = [row for row in rows if row["panel_seen_by_us"] is not None]
    # Only the request is an event time. The paint and panel figures are
    # upper bounds, set by when a capture finished.
    result = {
        "reload_to_request": describe(rows, "requested_us"),
        "reload_to_paint_upper_bound": describe(rows, "paint_seen_by_us"),
        # How much earlier the paint could have been than its upper bound.
        "widest_paint_uncertainty_ms": max(
            row["paint_seen_by_us"] - max(row["requested_us"], row["paint_last_missed_us"] or 0)
            for row in rows
        ) / 1000,
        "crash_panel_unidentified": len(rows) - len(seen),
    }
    if seen:
        result["kill_to_crash_panel_upper_bound"] = describe(seen, "panel_seen_by_us")
        result["widest_panel_uncertainty_ms"] = max(
            row["panel_seen_by_us"] - (row["panel_last_missed_us"] or 0) for row in seen
        ) / 1000
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--clients", choices=[2, 5], type=int, required=True)
    workload = parser.add_mutually_exclusive_group()
    workload.add_argument("--pairs", type=int, default=10)
    workload.add_argument(
        "--hidden", type=int, metavar="PAIRS",
        help="Hide a sidebar, then reveal it one second after each edit",
    )
    workload.add_argument(
        "--mix",
        type=int,
        metavar="ROUNDS",
        help="Time ten mixed sidebar edits per round",
    )
    workload.add_argument(
        "--resume",
        type=int,
        metavar="ROUNDS",
        help="Time resume after 200 missed edits",
    )
    workload.add_argument(
        "--wake",
        type=int,
        metavar="ROUNDS",
        help="Suspend a browser while it misses 200 edits, then time its first sidebar capture and catch-up",
    )
    workload.add_argument(
        "--upload",
        type=int,
        metavar="ROUNDS",
        help="Time 200 queued edits from reconnect to the last visible sidebar change",
    )
    parser.add_argument(
        "--rtt-ms", type=int, help="Upper bound on simulated round trip to the relay"
    )
    parser.add_argument("--engine", choices=["Chromium", "Gecko"])
    parser.add_argument(
        "--stall-renderer", metavar="SECONDS", type=int,
        help="Suspend the page helper before the first drag in each mixed round and wait this many seconds",
    )
    parser.add_argument(
        "--restart-renderer", action="store_true",
        help="Kill the page helper during the split in each mixed round, then reload before the next close",
    )
    parser.add_argument(
        "--direct-tls",
        action="store_true",
        help="Pair fresh test devices on a loopback relay with mutual TLS",
    )
    parser.add_argument(
        "--traffic",
        action="store_true",
        help="Count TCP payload bytes in both directions on the test relay",
    )
    parser.add_argument(
        "--folder-tabs",
        type=int,
        help="Load a folder with 2 to 10,000 tabs in the visible Space before timing",
    )
    parser.add_argument(
        "--failure-frame", type=Path,
        help="Save a PNG of the private test display if the trial fails",
    )
    parser.add_argument(
        "--stages", action="store_true",
        help="Time the local save, relay commit and each receiver commit on one Linux clock",
    )
    parser.add_argument("--trace", type=Path, required=True)
    args = parser.parse_args()
    handoff = bool(os.getenv("MELLOW_TEST_HANDOFF"))
    if args.stages and (handoff or any(
        v is not None for v in (args.hidden, args.resume, args.wake, args.upload)
    )):
        parser.error("Use --stages with --pairs or --mix. Omit --handoff.")
    if handoff and any(v is not None for v in (
        args.hidden, args.mix, args.resume, args.wake, args.upload, args.folder_tabs,
    )):
        parser.error("Use --handoff with --pairs in a fresh browser profile.")
    if args.folder_tabs is not None and not 2 <= args.folder_tabs <= 10_000:
        parser.error("Choose between 2 and 10,000 tabs for the test folder.")
    if args.stall_renderer is not None and (
        args.mix is None or not 0 <= args.stall_renderer <= 60
    ):
        parser.error("Use --stall-renderer with --mix and a wait of 0 to 60 seconds.")
    if args.restart_renderer and (args.mix is None or args.stall_renderer is not None):
        parser.error("Use --restart-renderer with --mix. Omit --stall-renderer.")
    sync_only = any(v is not None for v in (args.resume, args.wake, args.upload))
    if sync_only and args.engine is not None:
        parser.error(
            "Resume, wake and upload trials do not load pages. Use --engine with --pairs, --hidden or --mix."
        )
    if not sync_only and args.engine is None:
        args.engine = "Chromium"
    if args.resume is not None and not 1 <= args.resume <= 1000:
        parser.error("Choose between 1 and 1,000 resume trials.")
    if args.wake is not None and not 1 <= args.wake <= 1000:
        parser.error("Choose between 1 and 1,000 wake trials.")
    if args.upload is not None and not 1 <= args.upload <= 1000:
        parser.error("Choose between 1 and 1,000 upload trials.")
    if args.mix is not None and not 1 <= args.mix <= 2000:
        parser.error("Choose between 1 and 2,000 rounds of mixed edits.")
    if args.hidden is not None:
        args.pairs = args.hidden
    if not 1 <= args.pairs <= 10000:
        parser.error("Choose between 1 and 10,000 open/close pairs.")
    if args.rtt_ms is not None and not 1 <= args.rtt_ms <= 2000:
        parser.error("Choose a simulated round trip between 1 and 2,000 ms.")
    if not os.environ.get("MELLOW_CEF_OSR"):
        parser.error("Run through scripts/desktop-lab.sh or set MELLOW_CEF_OSR.")
    start = time.monotonic()
    traffic = {} if args.traffic else None
    with (
        args.trace.open("x") as trace,
        tempfile.TemporaryDirectory(
            prefix=test_directory_prefix("mellow-pixels-")
        ) as directory,
    ):
        recoveries = {}
        rows = trial(
            Path(directory),
            args.clients,
            args.pairs,
            trace,
            args.engine,
            args.rtt_ms,
            args.resume,
            args.mix,
            traffic,
            args.stall_renderer,
            args.folder_tabs,
            args.upload,
            args.direct_tls,
            args.failure_frame,
            args.hidden is not None,
            record_stages=args.stages,
            wakes=args.wake or 0,
            restart_renderer=args.restart_renderer,
            recoveries=recoveries,
        )
    process = resource.getrusage(resource.RUSAGE_CHILDREN)
    summary = {
        "clients": args.clients,
        **link_parameters(args.rtt_ms),
        "total_s": round(time.monotonic() - start, 2),
        "child_cpu_s": round(process.ru_utime + process.ru_stime, 2),
    }
    if args.direct_tls:
        summary["direct_tls"] = True
    if args.folder_tabs:
        summary.update(folder_tabs=args.folder_tabs, setup_s=rows[0]["setup_s"])
    if args.upload:
        summary.update(
            queued_per_trial=200,
            upload=describe(rows, "upload_us"),
            live=describe(rows, "live_us"),
            confirmed=describe(rows, "confirmed_us"),
        )
        if all(r.get("accept_us") is not None for r in rows):
            summary["accepted"] = describe(rows, "accept_us")
    elif args.resume:
        summary.update(missed_per_trial=200, resume=describe(rows, "resume_us"))
    elif args.wake:
        summary.update(
            missed_per_trial=200,
            **wake_first_counts(rows),
            first_visible=describe(rows, "first_visible_us"),
            caught_up=describe(rows, "caught_up_us"),
        )
    elif handoff:
        summary.update(engine=args.engine, handoff=describe(rows, "remote_us"))
    elif args.hidden:
        summary.update(
            engine=args.engine,
            hidden=describe(rows, "hidden_us"),
            reveal=describe(rows, "reveal_us"),
        )
    else:
        summary.update(
            engine=args.engine,
            slowest_peer=describe(rows, "remote_us"),
            all=describe(rows),
        )
        for kind in dict.fromkeys(r["kind"] for r in rows):
            summary[kind] = describe([r for r in rows if r["kind"] == kind])
    if args.mix:
        summary["split_preview"] = describe([r for r in rows if "preview_us" in r], "preview_us")
    if args.stall_renderer is not None:
        summary["seconds_before_edit"] = args.stall_renderer
        summary.update(suspended_stats(rows))
    if args.restart_renderer:
        summary.update(restart_stats(rows))
        summary["recovery"] = recovery_stats([r.row for r in recoveries.values()])
    if args.stages:
        summary["stages"] = {
            field.removesuffix("_us"): describe(rows, field)
            for field in (
                "saved_us", "relay_us", "last_apply_us", "save_to_relay_us", "max_paint_delay_us"
            )
        }
    if traffic:
        total = traffic["to_relay"] + traffic["from_relay"]
        summary["traffic"] = dict(
            traffic, total_bytes=total, bytes_per_trial=round(total / len(rows), 2)
        )
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
