"""Partition a Rust test executable, preserving libtest's serial execution in each prefix."""

import fcntl
import hashlib
import json
import os
import re
import subprocess as sp
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from release_jobs import GIB, STOP, execute, fits

SCRIPT = Path(__file__).with_name("windows-smoke.py")


def partition(names, serial, timings, count):
    lanes = [[] for _ in range(count)]
    totals = [0.0] * count
    alone = []
    for name in sorted(names, key=lambda n: -timings.get(n, 10)):
        if any(part in name for part in serial):
            alone.append(name)
            continue
        lane = totals.index(min(totals))
        lanes[lane].append(name)
        totals[lane] += timings.get(name, 10)
    return [lane for lane in lanes if lane], alone


def clone(template, directory):
    sp.run(["cp", "-a", "--reflink=auto", template / "wine", directory / "wine"], check=True)
    original = Path((template / "home-path").read_text())
    for link in (directory / "wine").rglob("*"):
        if link.is_symlink():
            target = link.readlink()
            for home in (original, Path.home()):
                if target.is_relative_to(home):
                    local = directory / "home" / target.relative_to(home)
                    local.mkdir(parents=True, exist_ok=True)
                    link.unlink()
                    link.symlink_to(local)
                    break


def record(line, previous, results):
    match = re.fullmatch(rb"test (\S+) \.\.\. (ok|FAILED)\s*", line)
    if match:
        now = time.monotonic()
        results[match[1].decode()] = [match[2].decode(), round(now - previous, 3)]
        return now
    return previous


def warm(base, prefix, test, output, memory):
    """Start Gecko in the prefix before anything copies it. Its first start in a
    new prefix can crash in Wine. The next one must succeed."""
    starts = []
    for number in (1, 2):
        log = output / f"warm-{number}.log"
        start = time.monotonic()
        code, _ = execute([*base, "--warm", prefix, "--exact", test], log, memory)
        starts.append(dict(passed=not code, seconds=round(time.monotonic() - start, 2),
                           crash=b"c0000005" in log.read_bytes().lower(), log=str(log)))
    print("Gecko warm-up:", json.dumps(starts), flush=True)
    if not starts[-1]["passed"]:
        raise RuntimeError(f"Gecko does not start in a warm Wine prefix. See {log}")
    return starts


def run(archive, binary, count, output, state, spec):
    output.mkdir(parents=True, exist_ok=True)
    state.mkdir(parents=True, exist_ok=True, mode=0o700)
    if state.is_symlink() or state.stat().st_uid != os.getuid() or state.stat().st_mode & 0o077:
        raise ValueError(f"Use a private state directory: {state}")
    with (state / "lock").open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return run_locked(archive, binary, count, output, state, spec)


def run_locked(archive, binary, count, output, state, spec):
    memory = spec["memory"]
    with archive.open("rb") as stream:
        key = hashlib.file_digest(stream, "sha256")
    key.update(SCRIPT.read_bytes())
    key.update(sp.check_output(["wine", "--version"]))
    key.update(spec["warm"].encode())
    template = state / key.hexdigest()
    base = [sys.executable, "-B", SCRIPT, archive, "--binary", binary]
    if not template.exists():
        with tempfile.TemporaryDirectory(dir=state) as stage:
            code, _ = execute([*base, "--prepare", stage], output / "prepare.log", memory)
            if code:
                raise RuntimeError(f"Wine setup failed. See {output}/prepare.log")
            starts = warm(base, stage, spec["warm"], output, memory)
            (Path(stage) / "warm.json").write_text(json.dumps(starts))
            (Path(stage) / "home-path").write_text(str(Path(stage).resolve() / "home"))
            Path(stage).rename(template)
    starts = json.loads((template / "warm.json").read_text())
    base += ["--template", template]
    listing = output / "list.log"
    code, _ = execute([*base, "--list-tests"], listing, memory)
    names = re.findall(r"^(\S+): test$", listing.read_text(), re.M)
    if code or len(set(names)) < spec["minimum"] or len(set(names)) != len(names):
        raise RuntimeError(f"Windows test listing failed or found {len(names)} tests. See {listing}")
    timing = state / "timings.json"
    previous = json.loads(timing.read_text()) if timing.exists() else {}
    if count == 3 and not (previous.get("two_peak") and
                           fits(max(3 * memory, 3.6 * previous["two_peak"] / GIB))):
        print("Three lanes need a measured two-lane run and more headroom.")
        count = 2
    while count > 1 and not fits(count * memory):
        count -= 1
    timings = previous.get("times", {})
    lanes, serial = partition(names, spec["serial"], timings, count)
    attempts = []

    def lane(label, tests):
        log = output / f"{label}.log"
        report = output / f"{label}.json"
        start = time.monotonic()
        print(label, len(tests), "tests", log, flush=True)
        report.unlink(missing_ok=True)
        status, peak = execute([*base, "--report", report, "--exact", *tests], log, memory)
        results = json.loads(report.read_text()) if report.exists() else {}
        failed = [name for name in tests if results.get(name, [None])[0] != "ok"]
        if status and not failed:
            raise RuntimeError(f"Wine failed after the tests. See {log}")
        if not results or set(results) != set(tests):
            raise RuntimeError(f"Incomplete lane. See {log}")
        info = dict(lane=label, seconds=round(time.monotonic() - start, 2), peak=peak,
                    failed=failed, log=str(log))
        print(json.dumps(info), flush=True)
        return info, results

    with ThreadPoolExecutor(count) as pool:
        try:
            parallel = list(pool.map(lane, (f"lane-{i+1}" for i in range(len(lanes))), lanes))
        except KeyboardInterrupt:
            STOP.set()
            raise
    for info, results in parallel:
        attempts.append(info)
        timings.update({name: seconds for name, (_, seconds) in results.items()})
    if count == 2 and len(parallel) == 2 and all(item["peak"] for item in attempts):
        previous["two_peak"] = max(item["peak"] for item in attempts)
    failed = []
    flaky = []
    if serial:
        info, results = lane("serial", serial)
        attempts.append(info)
        failed.extend(info["failed"])
        timings.update({name: seconds for name, (_, seconds) in results.items()})
    if count > 1:
        for index, name in enumerate(name for info, _ in parallel for name in info["failed"]):
            info, _ = lane(f"retry-{index+1}", [name])
            attempts.append(info)
            (failed if info["failed"] else flaky).append(name)
    else:
        failed.extend(name for info, _ in parallel for name in info["failed"])
    timing.write_text(json.dumps({**previous, "times": timings}, indent=2))
    summary = dict(tests=len(names), failed=failed, flaky=flaky, attempts=attempts, warm=starts)
    (output / "lanes.json").write_text(json.dumps(summary, indent=2))
    print("Windows tests:", len(names), "failed:", failed, "flaky:", flaky)
    return int(bool(failed or flaky))
