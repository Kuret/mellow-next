"""Suggest peer frame ranges from a fixed-camera sidebar recording."""

import csv
import subprocess as sp
from collections import deque
from typing import NamedTuple

# Enough pixels to identify a row of text. Keep only the calibration frames,
# three recent frames and the current comparisons, even for long recordings.
WIDTH, HEIGHT = 32, 12
SIZE = WIDTH * HEIGHT
HOLD = 3


class Gesture(NamedTuple):
    sender: int
    mark: str
    start: int  # last frame before the gesture could have begun
    reference: int


def check_areas(areas):
    if not 2 <= len(areas) <= 5:
        raise ValueError("Give one area for each of two to five devices.")
    for i, (x, y, w, h) in enumerate(areas):
        if (
            not (0 <= x < x + w <= 32768 and 0 <= y < y + h <= 32768)
            or w < WIDTH
            or h < HEIGHT
        ):
            raise ValueError(
                f"Area {i + 1} needs nonnegative X and Y and at least {WIDTH} × {HEIGHT} pixels."
            )
        for a, b, c, d in areas[:i]:
            if x < a + c and a < x + w and y < b + d and b < y + h:
                raise ValueError("Use separate areas for each device.")


def overlays(areas):
    check_areas(areas)
    return "".join(
        f"drawbox=x={x}:y={y}:w={w}:h={h}:color=yellow:t=2,"
        f"drawtext=text={i}:fontsize=16:x={x + 2}:y={y + 1}:fontcolor=yellow:box=1:boxcolor=black,"
        for i, (x, y, w, h) in enumerate(areas, 1)
    )


def script(stream, devices, frames, bounds):
    reader = csv.reader(stream, strict=True)
    if next(reader, []) != ["edit", "sender", "gesture", "reference"]:
        raise ValueError("Use the header edit,sender,gesture,reference.")
    notes = []
    end = -1
    for n, row in enumerate(reader, 1):
        try:
            if len(row) != 4 or row[0] != str(n):
                raise ValueError(
                    "Check the edit number, sender, gesture and reference."
                )
            _, sender, mark, ref = row
            if sender not in map(str, range(1, devices + 1)):
                raise ValueError("The sender must be a device number.")
            start, finish = bounds(mark, frames)
            if start < HOLD - 1 or start < end:
                raise ValueError(
                    "Leave three steady frames before each gesture, after the previous edit."
                )
            if (
                not ref.isascii()
                or not ref.isdigit()
                or not HOLD - 1 <= int(ref) < (notes[0].start if notes else start)
            ):
                raise ValueError(
                    "Choose a reference with three steady frames before the first timed gesture."
                )
            end = finish
            notes.append(Gesture(int(sender), mark, start, int(ref)))
        except ValueError as exc:
            raise ValueError(f"CSV line {reader.line_num}. {exc}") from exc
    if not notes:
        raise ValueError("Mark at least one gesture.")
    return notes


def patches(source, areas):
    """One stack of grayscale patches per source frame, in presentation order."""
    check_areas(areas)
    count = len(areas)
    filters = ["[0:V:0]split=" + str(count) + "".join(f"[s{i}]" for i in range(count))]
    for i, (x, y, w, h) in enumerate(areas):
        # FFmpeg normally moves an out-of-bounds crop to the nearest edge.
        # Fail that recording instead, including after camera rotation.
        filters.append(
            f"[s{i}]crop=w='if(lte({x + w},iw),{w},iw+1)':h='if(lte({y + h},ih),{h},ih+1)'"
            f":x={x}:y={y}:exact=1,scale={WIDTH}:{HEIGHT}:flags=area,format=gray[p{i}]"
        )
    filters.append(
        "".join(f"[p{i}]" for i in range(count)) + f"vstack=inputs={count}[out]"
    )
    args = [
        "ffmpeg",
        "-nostdin",
        "-v",
        "error",
        "-xerror",
        *source,
        "-filter_complex_threads",
        "1",
        "-filter_complex",
        ";".join(filters),
        "-map",
        "[out]",
        "-fps_mode",
        "passthrough",
        "-pix_fmt",
        "gray",
        "-f",
        "rawvideo",
        "pipe:1",
    ]
    with sp.Popen(args, stdout=sp.PIPE, stderr=sp.DEVNULL) as decoder:
        try:
            while frame := decoder.stdout.read(count * SIZE):
                if len(frame) != count * SIZE:
                    raise ValueError("The recording ended in the middle of a frame.")
                yield tuple(frame[i : i + SIZE] for i in range(0, len(frame), SIZE))
            if decoder.wait() != 0:
                raise ValueError(
                    "Could not read these areas. Check the recording and the area coordinates."
                )
        finally:
            if decoder.poll() is None:
                decoder.kill()


def close(a, b):
    return sum(abs(x - y) > 18 for x, y in zip(a, b)) <= SIZE // 50


def dimmed_match(frame, old, target):
    # Opening Finder for the next edit can dim the whole sidebar. Accept
    # only a nearly uniform shift after an already confirmed match. Pure
    # brightness transitions (two flat patches) remain ambiguous.
    change = round((sum(target) - sum(frame)) / SIZE)
    if not 1 <= change <= 64:
        return False
    if sum(abs(a + change - b) > 10 for a, b in zip(frame, target)) > SIZE // 50:
        return False
    offset = round((sum(old) - sum(target)) / SIZE)
    return sum(abs(a - b - offset) >= 30 for a, b in zip(old, target)) >= 12


def steady(trio):
    # Reject gross movement or exposure changes even in a patch with good
    # contrast. The first and last frames must agree with the middle one.
    a, b, c = trio
    if close(a, b) and close(b, c):
        return b
    return None


class Match:
    def __init__(self, start, before, target):
        self.last_old = start
        self.first_new = None
        self.consecutive = 0
        self.old = before
        self.new = target
        self.changed = []
        if before is not None and target is not None:
            self.changed = [
                (i, a, b, max(12, abs(a - b) // 5))
                for i, (a, b) in enumerate(zip(before, target))
                if abs(a - b) >= 40
            ]
        self.unclear = len(self.changed) < 12

    def see(self, index, frame):
        if self.unclear:
            return
        old = new = 0
        for i, a, b, tolerance in self.changed:
            old += abs(frame[i] - a) <= tolerance
            new += abs(frame[i] - b) <= tolerance
        # A cropped cursor or a flash changing just part of a word is
        # insufficient. Also check the pixels around the visible change.
        need = len(self.changed) - len(self.changed) // 12
        if new >= need and close(frame, self.new):
            self.consecutive += 1
            if self.consecutive == HOLD and self.first_new is None:
                self.first_new = index - HOLD + 1
        else:
            if self.first_new is not None:
                # The target disappeared before the next gesture. Don't
                # silently substitute a later matching state.
                self.unclear = not dimmed_match(frame, self.old, self.new)
            elif old >= need and close(frame, self.old):
                self.last_old = index
            self.consecutive = 0

    def mark(self):
        if self.unclear or self.first_new is None:
            return "unclear"
        if self.first_new == self.last_old + 1:
            return str(self.first_new)
        return f"{self.last_old}:{self.first_new}"


def suggest(notes, device_count, samples, length):
    """Return only frame numbers. Keep the unmodified gesture marks."""
    wanted = {note.reference for note in notes}
    calibration = {}
    recent = deque(maxlen=HOLD)
    rows = []
    current = None
    active = {}
    next_note = iter(notes)
    pending = next(next_note)

    def finish():
        marks = [
            active[i].mark() if i in active else "-" for i in range(1, device_count + 1)
        ]
        rows.append([len(rows) + 1, current.sender, current.mark, *marks])

    def stable():
        return [steady(trio) for trio in zip(*recent)]

    count = 0
    for index, frame in enumerate(samples):
        count += 1
        recent.append(frame)
        if index in wanted:
            calibration[index] = stable()
        for i, test in active.items():
            test.see(index, frame[i - 1])
        if pending and index == pending.start:
            if current:
                finish()
            current, pending = pending, next(next_note, None)
            active = {
                i: Match(index, before, target)
                for i, (before, target) in enumerate(
                    zip(stable(), calibration[current.reference]), 1
                )
                if i != current.sender
            }
    if count != length or pending or not current:
        raise ValueError("The decoded frames do not match the recording’s timestamps.")
    finish()
    return rows
