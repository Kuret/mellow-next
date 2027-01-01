#!/usr/bin/env python3
"""Stop at the first missed cold start. Keep one log per fresh process."""

import argparse
import os
import re
import subprocess as sp
import tempfile
from fractions import Fraction
from pathlib import Path

from release_jobs import disk


def detection(rate, count):
    return 1 - (1 - float(rate)) ** count


def check(binary, scenario, count, rate, logs):
    logs.mkdir(parents=True, exist_ok=True)
    env = {**os.environ, "MELLOW_TEST_STARTS": "1", "MELLOW_GECKO_LOG": "1"}
    env.pop("MELLOW_TEST_REOPEN", None)
    clean = 0
    for index in range(1, count + 1):
        log = logs / f"{scenario}-{index}.log"
        with log.open("xb") as out:
            try:
                status = sp.run(
                    [binary, scenario + "_starts", "--exact", "--ignored", "--nocapture"],
                    env=env, stdout=out, stderr=sp.STDOUT, timeout=90,
                ).returncode
            except sp.TimeoutExpired:
                status = 124
        if status or not re.search(rb"^test result: ok\. 1 passed;", log.read_bytes(), re.M):
            print(f"Failed on start {index}. See {log}")
            break
        clean += 1
        print(f"Clean start {index} of {count}", flush=True)
    print(f"{clean} clean starts. Chance of detecting a failure at {rate} per "
          f"independent start: {detection(rate, clean):.2%}. Logs in {logs}")
    return int(clean != count)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scenario", choices=["pair", "gecko", "chromium"])
    parser.add_argument("count", type=int)
    parser.add_argument("--rate", type=Fraction, default=Fraction(3, 130))
    parser.add_argument("--logs", type=Path)
    parser.add_argument("--binary", type=Path)
    args = parser.parse_args()
    if not 0 < args.rate <= 1 or args.count < 1:
        parser.error("Choose a positive count and a --rate greater than 0 and at most 1.")
    if not args.binary:
        import json
        build = sp.check_output([
            "cargo", "test", "--locked", "-p", "mellow-host", "--test", "startup",
            "--no-run", "--message-format=json",
        ])
        args.binary, = [event["executable"] for event in map(json.loads, build.splitlines())
                        if event.get("executable") and event["target"]["name"] == "startup"]
    logs = args.logs or Path(tempfile.mkdtemp(dir=disk(), prefix="mellow-cold-"))
    raise SystemExit(check(args.binary, args.scenario, args.count, args.rate, logs))
