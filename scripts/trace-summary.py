#!/usr/bin/env python3
"""Check Mellow Next traces and compute percentiles from the slowest peer for each edit."""

import argparse
import json
import math
from collections import Counter
from pathlib import Path


def check(condition, message):
    if not condition:
        raise ValueError(message)


def sample(row, index, peers):
    check(not row.get("failed") and "timeout_us" not in row, "Failed or timed-out edit.")
    if "trial" in row:
        check(row["trial"] == index + 1 and row["converged"], "Incomplete resume trial.")
        check(
            row["from"] == 200 * index and row["through"] == 200 * (index + 1), "Resume cursor gap."
        )
        check(row["peer"] == index % peers, "Unexpected returning peer.")
        return "resume", row["peer"], row["elapsed_us"]
    if "visible_us" in row:
        kind, times, sender = "pixels", row["visible_us"], row["sender"] - 1
        check(row["action"] == index + 1 and sender == index // 2 % peers, "Action gap.")
        check(row["kind"] == ("close" if index % 2 else "open"), "Unexpected tab state.")
    elif "peer_apply_upper_us" in row:
        kind, times, sender = "burst", row["peer_apply_upper_us"], row["sender"]
        check(row["seq"] == index + 2, "Burst sequence gap.")
    else:
        kind, times, sender = "model", row["apply_us"], row["sender"]
        check(row["seq"] == index + 1 and sender == index % peers, "Model sequence gap.")
    check(len(times) == peers and 0 <= sender < peers, "Unexpected peer count or sender.")
    check(all(type(t) is int and t >= 0 for t in times), "Invalid timing.")
    if kind != "pixels":
        check(0 <= row["commit_us"] <= min(times), "An edit appeared before the relay commit.")
    worst = max(t for i, t in enumerate(times) if i != sender)
    key = "slowest_peer_upper_us" if kind == "burst" else "slowest_peer_us"
    check(row[key] == worst, "Slowest peer time does not match individual observations.")
    return kind, sender, worst


def summarize(paths, peers, expected):
    counts, values, operations = Counter(), [], set()
    kind = None
    for path in paths:
        before = len(values)
        with path.open() as stream:
            for index, line in enumerate(stream):
                try:
                    row = json.loads(line)
                    observed, sender, elapsed = sample(row, index, peers)
                    check(kind in (None, observed), "Incompatible timing metrics.")
                    kind = observed
                    check(type(elapsed) is int and elapsed >= 0, "Invalid timing.")
                    if "op" in row:
                        check(row["op"] not in operations, "Duplicate operation.")
                        operations.add(row["op"])
                    counts[sender] += 1
                    values.append(elapsed)
                except (KeyError, TypeError, ValueError) as error:
                    raise ValueError(f"{path}:{index + 1}: {error}") from error
        check(len(values) > before, f"{path} is empty.")
        if kind == "pixels":
            check((len(values) - before) % 2 == 0, f"{path} ends with an open tab.")
    check(len(values) == expected, f"Expected {expected} samples, found {len(values)}.")
    values.sort()
    return {
        "metric": kind,
        "peers": peers,
        "samples": len(values),
        "trials_by_peer" if kind == "resume" else "edits_by_sender": [
            counts[i] for i in range(peers)
        ],
        **{f"p{p}_us": values[math.ceil(p * len(values) / 100) - 1] for p in (50, 95, 99)},
        "worst_us": values[-1],
        "one_second_misses": sum(t >= 1_000_000 for t in values),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("peers", type=int)
    parser.add_argument("samples", type=int, help="expected total across all files")
    parser.add_argument("traces", type=Path, nargs="+")
    args = parser.parse_args()
    if (
        args.peers < 2
        or args.samples <= 0
        or len({p.resolve() for p in args.traces}) != len(args.traces)
    ):
        parser.error("Choose at least two peers, a positive sample count and distinct traces.")
    try:
        print(json.dumps(summarize(args.traces, args.peers, args.samples)))
    except (OSError, ValueError) as error:
        parser.error(str(error))
