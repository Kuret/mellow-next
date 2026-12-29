#!/usr/bin/env python3
"""Measure the time from each gesture to the last visible sidebar change on camera."""

import argparse
import csv
import itertools
import json
import math
import re
import subprocess as sp
import sys
from collections import Counter
from contextlib import closing
from fractions import Fraction
from pathlib import Path

MISSING = {"timeout", "disconnected", "suspended", "unclear"}


def camera_file(path):
    if not path.is_file() or path.suffix.lower() not in {".mp4", ".mov"}:
        raise ValueError("Choose an original MP4 or MOV recording.")
    return ["-protocol_whitelist", "file", "-f", "mov", "-i", str(path.resolve())]


def timestamps(recording):
    result = sp.run(
        [
            "ffprobe",
            "-v",
            "error",
            "-select_streams",
            "V:0",
            "-show_entries",
            "stream=time_base:frame=pts",
            "-of",
            "json",
            *camera_file(recording),
        ],
        capture_output=True,
        check=True,
    )
    if result.stderr:
        raise ValueError("The camera recording has decoding errors.")
    try:
        info = json.loads(result.stdout)
        (stream,) = info["streams"]
        tick = Fraction(stream["time_base"]) * 1_000_000
        pts = [frame["pts"] for frame in info["frames"]]
    except (KeyError, TypeError, ValueError, ZeroDivisionError) as error:
        raise ValueError(
            "The recording needs a presentation timestamp for every frame."
        ) from error
    if tick <= 0 or len(pts) < 2 or any(type(t) is not int for t in pts):
        raise ValueError("The recording has no usable frame timestamps.")
    if any(b <= a for a, b in itertools.pairwise(pts)):
        raise ValueError("Frame timestamps must increase in display order.")
    return [(t - pts[0]) * tick for t in pts]


def view(recording, first, overlay=""):
    # Number each decoded frame before it reaches the player. A player-side
    # counter can reset on seek. The pipe can't seek or write a numbered copy.
    if not 0 <= first < len(timestamps(recording)):
        raise ValueError("Choose a starting frame in the recording.")
    filters = (
        f"trim=start_frame={first},{overlay}"
        f"drawtext=start_number={first}:text='%{{n}}':fontsize=40:x=14:y=14:"
        "fontcolor=white:box=1:boxcolor=black,settb=1/8,setpts=N"
    )
    with sp.Popen(
        [
            "ffmpeg",
            "-nostdin",
            "-v",
            "error",
            *camera_file(recording),
            "-map",
            "0:V:0",
            "-an",
            "-sn",
            "-vf",
            filters,
            "-r",
            "8",
            "-fps_mode",
            "cfr",
            "-pix_fmt",
            "yuv444p",
            "-f",
            "yuv4mpegpipe",
            "pipe:1",
        ],
        stdout=sp.PIPE,
        stderr=sp.DEVNULL,
    ) as decoder:
        try:
            sp.run(
                [
                    "ffplay",
                    "-v",
                    "error",
                    "-sync",
                    "video",
                    "-noframedrop",
                    "-protocol_whitelist",
                    "pipe",
                    "-f",
                    "yuv4mpegpipe",
                    "-i",
                    "pipe:0",
                ],
                stdin=decoder.stdout,
                check=True,
            )
            if decoder.poll() not in (0, None):
                raise ValueError(
                    "FFmpeg could not number the frames. Check for drawtext support."
                )
        finally:
            if decoder.poll() is None:
                decoder.kill()


def bounds(mark, length):
    # A single frame means the change was absent in the preceding frame.
    # An explicit range covers glare, blur and partial scanout.
    if not re.fullmatch(r"[0-9]+(:[0-9]+)?", mark):
        raise ValueError("Enter a frame number or a range such as 100:102.")
    first, *rest = map(int, mark.split(":"))
    a, b = (first, rest[0]) if rest else (first - 1, first)
    if not 0 <= a < b < length:
        raise ValueError(
            "Include a frame before the change and a frame after it, both in this clip."
        )
    return a, b


def bracket(mark, times):
    a, b = bounds(mark, len(times))
    return times[a], times[b]


def edits(stream, times, margin):
    reader = csv.reader(stream, strict=True)
    header = next(reader, [])
    devices = len(header) - 3
    if not 2 <= devices <= 5 or header != [
        "edit",
        "sender",
        "gesture",
        *map(str, range(1, devices + 1)),
    ]:
        raise ValueError(
            "Use the header edit,sender,gesture,1,2 and add a column for each extra device."
        )
    previous = times[0]
    for number, row in enumerate(reader, 1):
        try:
            if len(row) != len(header) or row[0] != str(number):
                raise ValueError("Check the edit number and device columns.")
            if row[1] not in header[3:]:
                raise ValueError("The sender must be a device number.")
            sender = int(row[1])
            before, after = bracket(row[2], times)
            if before < previous:
                raise ValueError("Finish one edit before starting another.")
            previous = after
            missing = {}
            visible = {}
            for device, cell in enumerate(row[3:], 1):
                if device == sender:
                    if cell != "-":
                        raise ValueError("Mark the sender’s own column with a dash.")
                elif cell in MISSING:
                    missing[device] = cell
                else:
                    lo, hi = bracket(cell, times)
                    if hi <= before:
                        raise ValueError("A peer changed before the gesture.")
                    visible[device] = lo, hi
                    previous = max(previous, hi)
        except ValueError as error:
            raise ValueError(f"CSV line {reader.line_num}. {error}") from error

        # The last peer to change can be a different device at each end
        # of the interval. Take both maxima before computing percentiles.
        low = max((lo for lo, _ in visible.values()), default=after)
        high = max((hi for _, hi in visible.values()), default=before)
        yield {
            "devices": devices,
            "edit": number,
            "sender": sender,
            "missing": missing,
            "last_seen": [peer for peer, (_, hi) in visible.items() if hi == high],
            "lower_us": max(0, math.floor(low - after - margin)),
            "upper_us": None if missing else math.ceil(high - before + margin),
        }


def summarize(rows, expected):
    if not rows or len(rows) != expected:
        raise ValueError(f"Expected {expected} edits and found {len(rows)}.")
    if len({r["devices"] for r in rows}) != 1:
        raise ValueError("Use the same number of devices in every clip.")
    # Don't discard an unknown measurement or call a timeout a success.
    # Include its known minimum and treat its upper bound as unbounded.
    lows = sorted(r["lower_us"] for r in rows)
    highs = sorted(r["upper_us"] for r in rows if r["upper_us"] is not None)

    def percentile(p):
        i = (p * len(rows) - 1) // 100
        return {"lower_us": lows[i], "upper_us": highs[i] if i < len(highs) else None}

    return {
        "devices": rows[0]["devices"],
        "edits": len(rows),
        "by_sender": dict(Counter(r["sender"] for r in rows)),
        "incomplete_edits": len(rows) - len(highs),
        "missing_observations": dict(
            Counter(v for r in rows for v in r["missing"].values())
        ),
        "slowest_peer": {f"p{p}": percentile(p) for p in (50, 95, 99, 100)},
        "within_ms": {
            ms: {
                "confirmed": sum(t <= ms * 1000 for t in highs),
                "ruled_out": sum(t > ms * 1000 for t in lows),
            }
            for ms in (100, 400, 800)
        },
        "at_least_one_second": sum(t >= 1_000_000 for t in lows),
        "possible_one_second_misses": len(rows) - sum(t < 1_000_000 for t in highs),
    }


def score(clips, expected, margin, include_events):
    seen = set()
    rows = []
    counts = []
    for index, (movie, marks) in enumerate(clips, 1):
        info = movie.stat()
        key = info.st_dev, info.st_ino
        if key in seen:
            raise ValueError("Each recording can appear only once.")
        seen.add(key)
        try:
            times = timestamps(movie)
            with marks.open(encoding="utf-8-sig", newline="") as stream:
                events = list(edits(stream, times, margin))
            if not events:
                raise ValueError("Mark at least one edit in each clip.")
        except (ValueError, csv.Error) as error:
            raise ValueError(f"Clip {index}. {error}") from error
        rows.extend({"clip": index, **event} for event in events)
        counts.append(len(times))
    return {
        "clip_frames": counts,
        "extra_margin_us": margin,
        **summarize(rows, expected),
        **({"events": rows} if include_events else {}),
    }


def suggest(args):
    import camera_marks

    areas = args.area
    camera_marks.check_areas(areas)
    length = len(timestamps(args.movie))
    with args.gestures.open(encoding="utf-8-sig", newline="") as stream:
        notes = camera_marks.script(stream, len(areas), length, bounds)
    with closing(camera_marks.patches(camera_file(args.movie), areas)) as samples:
        rows = camera_marks.suggest(notes, len(areas), samples, length)
    with args.out.open("x", encoding="utf-8", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(["edit", "sender", "gesture", *range(1, len(areas) + 1)])
        writer.writerows(rows)
    unknown = sum(row.count("unclear") for row in rows)
    print(
        f"Suggested marks for {len(rows)} edits. {unknown} observations need manual marks. "
        "Review all suggestions against the recording before scoring.",
        file=sys.stderr,
    )
    return int(unknown != 0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(required=True, dest="command")
    player = modes.add_parser("view", help="show frame numbers in ffplay")
    player.add_argument("movie", type=Path)
    player.add_argument(
        "--first-frame",
        type=int,
        default=0,
        help="start at this zero-based frame number",
    )
    find = modes.add_parser(
        "suggest", help="find likely sidebar changes in a fixed camera shot"
    )
    find.add_argument("movie", type=Path)
    find.add_argument(
        "gestures", type=Path, help="CSV with gesture marks and reference frames"
    )
    find.add_argument(
        "--out", type=Path, required=True, help="path for the new review CSV"
    )
    for mode in (player, find):
        mode.add_argument(
            "--area",
            action="append",
            type=int,
            nargs=4,
            metavar=("X", "Y", "WIDTH", "HEIGHT"),
            required=mode is find,
            help="one fixed area per device, in device order",
        )
    timing = modes.add_parser(
        "score", help="check the marks against the recorded frame times"
    )
    timing.add_argument(
        "--clip",
        required=True,
        action="append",
        type=Path,
        nargs=2,
        metavar=("MOVIE", "CSV"),
    )
    timing.add_argument(
        "--edits", required=True, type=int, help="expected total across all clips"
    )
    timing.add_argument(
        "--margin-us",
        type=int,
        default=0,
        help="extra uncertainty per edit in microseconds",
    )
    timing.add_argument(
        "--events", action="store_true", help="include one result per edit"
    )
    args = parser.parse_args()
    try:
        if args.command == "view":
            from camera_marks import overlays

            view(args.movie, args.first_frame, overlays(args.area) if args.area else "")
            return 0
        if args.command == "suggest":
            return suggest(args)
        if args.edits < 1 or args.margin_us < 0:
            parser.error("Use a positive edit count and a nonnegative margin.")
        result = score(args.clip, args.edits, args.margin_us, args.events)
        print(json.dumps(result, indent=2))
        return int(result["incomplete_edits"] != 0)
    except sp.CalledProcessError:
        parser.error("FFmpeg could not read or play the recording.")
    except (OSError, ValueError, csv.Error) as error:
        parser.error(str(error))


if __name__ == "__main__":
    raise SystemExit(main())
