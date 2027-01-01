#!/usr/bin/env python3
"""Verify Mellow packages from a Linux checkout. See docs/BUILD.md."""

import argparse
import fnmatch
import glob
import hashlib
import json
import os
import re
import shlex
import signal
import subprocess as sp
import sys
import tarfile
import tempfile
import time
import traceback
import zipfile
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
from pathlib import Path

import ci_checks
import password_package
from release_jobs import STOP, HeavyJobs, disk, execute, fits, scopes

ROOT = Path(__file__).resolve().parents[1]
CONFIG = Path(__file__).with_name("release_suites.json")


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def expand(config):
    suites = {}
    for group, base in config["suites"].items():
        profile = config.get("profiles", {}).get(base.get("profile"), {})
        base = {**config["defaults"], **profile, **base}
        base["env"] = {**profile.get("env", {}), **base.get("env", {})}
        variants = base.pop("variants", {group: ""})
        for name, changes in variants.items():
            if name in suites:
                raise ValueError(f"Duplicate suite {name}")
            if isinstance(changes, str):
                changes = {"args": changes}
            spec = {**base, **changes}
            spec["command"] += " " + spec.pop("args", "")
            spec["inputs"] = [
                path for item in spec.get("inputs", [])
                for path in config["inputs"].get(item, [item])
            ]
            for part in shlex.split(spec["command"]):
                if part.startswith(("scripts/", "helpers/")) and not any(
                        fnmatch.fnmatchcase(part, p) for p in spec["inputs"]):
                    spec["uncached"] = True
            if spec["inputs"]:
                spec["inputs"].extend(["scripts/release_check.py", "scripts/release_jobs.py"])
            suites[name] = spec
    return suites


def select(suites, tier, paths=None):
    _, groups, unknown = ci_checks.select(paths or [])
    selected = {}
    for name, suite in suites.items():
        level = suite["tier"]
        if tier == "nightly" or level == "nightly":
            if tier == level:
                selected[name] = suite
            continue
        if tier == "final" or unknown:
            selected[name] = suite
        elif level == "change":
            selected[name] = suite
        elif level == "matcher" or tier == "candidate" and level == "candidate":
            if paths is None or "*" in groups or groups.intersection(suite["groups"]):
                selected[name] = suite
    return selected, unknown


def members(path, extracted=None, *, final=False):
    """Hash actual contents, never CRCs or mtimes. Include relative paths and modes."""
    entries = {}
    if extracted:
        with tarfile.open(path) as source:
            source.extractall(extracted, filter="data")
        for file in extracted.rglob("*"):
            if file.is_symlink():
                entries[str(file.relative_to(extracted))] = ["link", str(file.readlink())]
            elif file.is_file():
                entries[str(file.relative_to(extracted))] = [file.stat().st_mode, sha(file)]
    else:
        with zipfile.ZipFile(path) as source:
            for info in source.infolist():
                if info.is_dir():
                    continue
                if info.filename in entries:
                    raise ValueError(f"Duplicate archive entry {info.filename}")
                with source.open(info) as stream:
                    entries[info.filename] = [info.external_attr, hashlib.file_digest(stream, "sha256").hexdigest()]
    if final:
        password_package.reject_distribution(entries)
    return entries


def digest(spec, sources, packages, binary=None):
    """A missing pattern or an unclassified file leaves no reusable identity."""
    if not spec.get("inputs"):
        return None
    data = {"suite": spec, "files": {}, "packages": {}}
    for pattern in spec["inputs"]:
        files = fnmatch.filter(sources, pattern)
        if not files:
            return None
        for file in files:
            if sources[file] is None:
                return None
            data["files"][file] = sources[file]
    if spec.get("binary"):
        if not binary:
            return None
        data["binary"] = sha(binary)
    for artifact, patterns in spec["artifacts"].items():
        entries, ignored = packages[artifact]
        keep = {}
        for pattern in patterns:
            names = fnmatch.filter(entries, pattern)
            if not names:
                return None
            keep.update({name: entries[name] for name in names})
        if any(not any(fnmatch.fnmatchcase(name, p) for p in ignored)
               for name in entries.keys() - keep.keys()):
            return None
        data["packages"][artifact] = keep
    return hashlib.sha256(json.dumps(data, sort_keys=True).encode()).hexdigest()


def reusable(row, key, force=False):
    return bool(key and not force and row and row["digest"] == key
                and row["result"] == "pass" and Path(row["log"]).is_file()
                and Path(row["log"]).stat().st_size > 0)


def count_tests(parser, output):
    if parser == "rust":
        return sum(map(int, re.findall(r"^test result: ok\. (\d+) passed;", output, re.M)))
    if parser == "node":
        return sum(map(int, re.findall(r"^# pass (\d+)$", output, re.M)))
    if parser == "python":
        return sum(map(int, re.findall(r"^Ran (\d+) tests? in ", output, re.M)))
    if parser == "android":
        match = re.search(r"^Android tests: (\d+) of \d+$", output, re.M)
        return int(match[1]) if match else 0
    if parser == "lanes":
        match = re.search(r"^Windows tests: (\d+) failed:", output, re.M)
        return int(match[1]) if match else 0
    return len(re.findall(parser, output, re.M))


def verdict(spec, code, output):
    count = count_tests(spec["report"], output)
    enough = count >= max(1, spec["minimum"])
    if spec.get("discovered"):
        match = re.search(r"^Android tests: \d+ of (\d+)$", output, re.M)
        enough = enough and match and int(match[1]) >= spec["discovered"]
    return ("pass" if code == 0 and enough else "fail"), count


def summary(directory, commit, rows, sums):
    table = ["| Suite | Result | Tests | Seconds | Run | Evidence |",
             "|---|---|---:|---:|---|---|"]
    for row in rows:
        table.append("| {suite} | {result} | {tests} | {seconds:.1f} | {run} | {log} |".format(**row))
        if "parallel_failure" in row:
            table.append("| {suite} | fail | {tests} | {seconds:.1f} | parallel | {log} |".format(**row["parallel_failure"]))
    text = "\n".join([f"# Release checks for {commit}", "", *table, "",
                      *(f"- {name} `{value}`" for name, value in sums.items())]) + "\n"
    print(text)
    (directory / "summary.md").write_text(text)
    (directory / "summary.json").write_text(json.dumps(
        dict(commit=commit, sha256=sums, results=rows), indent=2) + "\n")


def schedule(suites, jobs, run, blocked, reader=fits):
    """Reserve each job's full allowance until it finishes. Serial jobs run alone."""
    pending = sorted(suites, key=lambda n: -suites[n]["seconds"])
    active = {}
    with ThreadPoolExecutor(jobs) as pool:
        try:
            while pending or active:
                running = len(active)
                reserved = sum(suites[name]["memory"] for name in active.values())
                if len(active) < jobs and not STOP.is_set():
                    for name in pending:
                        spec = suites[name]
                        if active and (not spec["parallel"] or any(
                                not suites[n]["parallel"] for n in active.values())):
                            continue
                        if reader(spec["memory"], reserved):
                            pending.remove(name)
                            active[pool.submit(run, name)] = name
                            break
                    else:
                        if not active:
                            yield blocked(pending.pop(0))
                            continue
                    if len(active) < jobs and pending and len(active) > running:
                        continue
                if not active:
                    break
                for future in wait(active, return_when=FIRST_COMPLETED).done:
                    active.pop(future)
                    yield future.result()
        except KeyboardInterrupt:
            STOP.set()
            raise


def build_binary(options, log, gib):
    target = options.get("target")
    cmd = ["cargo", "test", "--locked", "--no-run", "--message-format=json",
           "-p", "mellow-host", "--test", options["test"]]
    if options.get("release"):
        cmd += ["--release"]
    if options.get("features"):
        cmd += ["--features", options["features"]]
    env = {}
    if target:
        cmd += ["--target", target]
        env = {
            "CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER": "x86_64-w64-mingw32-clang",
            "CC_x86_64_pc_windows_gnullvm": "x86_64-w64-mingw32-clang",
            "AR_x86_64_pc_windows_gnullvm": "llvm-ar",
        }
    code, _ = execute(cmd, log, gib, env)
    if code:
        raise RuntimeError(f"Test compilation failed. See {log}")
    for line in log.read_text().splitlines():
        if line.startswith("{"):
            event = json.loads(line)
            if event.get("executable") and event["target"]["name"] == options["test"]:
                return Path(event["executable"])
    raise RuntimeError(f"No test binary in {log}")


HEAVY = HeavyJobs()


def verify(args, config, suites, force, directory, work):
    commit = sp.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    values = dict(root=ROOT, commit=commit, lanes=args.lanes, state=args.results / "wine",
                  output=directory)
    paths = {name: Path(value["path"]).resolve() for name, value in config["artifacts"].items()}
    for override in args.artifact:
        key, value = override.split("=", 1)
        if key not in paths:
            raise ValueError(f"Unknown artifact {key}")
        paths[key] = Path(value).resolve()
    values.update(paths)
    values["evidence"] = args.results / "evidence"
    sums, packages, binaries, rows, queue = {}, {}, {}, [], {}
    files = sp.check_output(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"])
    sources = {}
    patterns = {p for spec in suites.values() for p in spec["inputs"]}
    for name in os.fsdecode(files).split("\0"):
        if name and any(fnmatch.fnmatchcase(name, pattern) for pattern in patterns):
            file = Path(name)
            sources[name] = [file.stat().st_mode, sha(file)] if file.is_file() else None
    if any(s.get("examples") for s in suites.values()):
        log = directory / "examples.log"
        code, _ = execute(["cargo", "build", "--locked", "-p", "mellow-wayland",
                           "--example", "smoke-pointer", "--example", "smoke-ime"], log, 6)
        for example in ("smoke-pointer", "smoke-ime"):
            name = "target/debug/examples/" + example
            sources[name] = sha(Path(name)) if not code else None
    cache = args.results / "cache"
    cache.mkdir(exist_ok=True)
    for name, spec in suites.items():
        row = dict(suite=name, commit=commit, result="fail", tests=0, seconds=0,
                   digest=None, run="rerun", log=str(directory / (name + ".log")))
        try:
            for key in spec["artifacts"]:
                if key not in packages:
                    definition = config["artifacts"][key]
                    path = paths[key]
                    if args.final:
                        sums[key] = sha(path)
                    if definition.get("whole"):
                        entries = {"*": sums.get(key) or sha(path)}
                    else:
                        destination = work / key if definition.get("extract") else None
                        entries = members(path, destination, final=args.final)
                        if destination:
                            values[definition["extract"]] = destination / "Mellow-Next"
                    packages[key] = entries, definition.get("ignore", [])
            binary = None
            if options := spec.get("binary"):
                identity = json.dumps(options, sort_keys=True)
                if identity not in binaries:
                    binaries[identity] = build_binary(options, directory / f"{name}-build.log", spec["memory"])
                binary = binaries[identity]
            if spec.get("examples"):
                if not sources["target/debug/examples/smoke-pointer"]:
                    raise RuntimeError(f"Example build failed. See {directory}/examples.log")
                spec["inputs"] += ["target/debug/examples/smoke-pointer", "target/debug/examples/smoke-ime"]
            key = row["digest"] = digest(spec, sources, packages, binary)
            index = cache / f"{name}-{key}.json"
            fresh = force or args.final or spec.get("uncached") or spec["tier"] == "nightly"
            old = None
            if key and not fresh and index.is_file():
                try:
                    old = json.loads(index.read_text())
                except (OSError, ValueError):
                    pass
            if reusable(old, key):
                rows.append({**old, "run": "reused", "verified_commit": old["commit"],
                             "commit": commit, "seconds": 0})
                continue
            context = {**values, "binary": binary, "suite": name}
            cmd = [value for part in shlex.split(spec["command"])
                   for value in (sorted(glob.glob(part)) if glob.has_magic(part)
                                 else [part.format(**context)])]
            env = {k: v.format(**context) for k, v in spec.get("env", {}).items()}
            queue[name] = {**spec, "row": row, "cmd": cmd, "environment": env}
        except Exception:
            Path(row["log"]).write_text(traceback.format_exc())
            rows.append(row)

    def run(name, blocked=False):
        spec = queue[name]
        row = spec["row"]
        log = Path(row["log"])
        start = time.monotonic()
        print("Starting", name, log, flush=True)
        try:
            if blocked:
                raise RuntimeError("Insufficient memory to keep 12 GiB free")
            def start_job():
                return execute(spec["cmd"], log, spec["memory"], spec["environment"],
                               timeout=spec.get("timeout", 3600), coordinator=spec["report"] == "lanes")

            if spec["memory"] >= 6 or spec["platform"] == "windows":
                with HEAVY.hold():
                    code, peak = start_job()
            else:
                code, peak = start_job()
            row.update(exit=code, peak_bytes=peak)
            output = log.read_text(errors="replace")
            row["result"], row["tests"] = verdict(spec, code, output)
            if not code and row["result"] == "fail":
                with log.open("a") as out:
                    print(f"Expected at least {spec['minimum']} tests, found {row['tests']}.", file=out)
            if spec["report"] == "lanes":
                report = json.loads((directory / "windows/lanes.json").read_text())
                row["lanes"] = report
                if report["flaky"] and not report["failed"]:
                    row["result"] = "flaky"
        except Exception:
            with log.open("a") as out:
                traceback.print_exc(file=out)
        row["seconds"] = round(time.monotonic() - start, 3)
        return row

    times = args.results / "seconds.json"
    try:
        durations = json.loads(times.read_text())
    except (OSError, ValueError):
        durations = {}
    for name in queue:
        queue[name]["seconds"] = durations.get(name, queue[name]["seconds"])

    def persist(row):
        # A later interruption should not discard a completed, expensive test.
        record = directory / (row["suite"] + ".json")
        record.write_text(json.dumps(row, indent=2) + "\n")
        if row["run"] == "reused":
            return
        if row["result"] == "pass":
            durations[row["suite"]] = row["seconds"]
            if args.final and not frozen:
                return
        if row["digest"]:
            path = cache / f"{row['suite']}-{row['digest']}.json"
            temp = record.with_suffix(".tmp")
            temp.write_bytes(record.read_bytes())
            temp.replace(path)

    frozen = False
    for row in rows:
        persist(row)
    retries = []
    for row in schedule(queue, args.jobs, run, lambda n: run(n, True)):
        persist(row)
        if (row["result"] == "fail" and args.jobs > 1 and queue[row["suite"]]["parallel"]
                and queue[row["suite"]].get("retry_alone") and row.get("exit") != 125):
            retries.append(row)
        else:
            rows.append(row)
    for first in retries:
        name = first["suite"]
        queue[name]["row"] = {**first, "log": str(directory / f"{name}-alone.log")}
        row = run(name)
        row["parallel_failure"] = first
        row["seconds"] += first["seconds"]
        if row["result"] == "pass":
            row["result"] = "flaky"
        rows.append(row)
        persist(row)
    scratch = directory / "seconds.json"
    scratch.write_text(json.dumps(durations, indent=2))
    scratch.replace(times)
    if args.final:
        for name, value in sums.items():
            if not paths[name].is_file() or sha(paths[name]) != value:
                log = directory / f"{name}-changed.log"
                log.write_text(f"{name} changed during verification")
                for row in rows:
                    if row["suite"] in suites and name in suites[row["suite"]]["artifacts"]:
                        row["result"] = "fail"
                        row["artifact_error"] = str(log)
                        persist(row)
        frozen = True
        for row in rows:
            if row["result"] == "pass":
                persist(row)
    if len(rows) < len(suites):
        for name in suites.keys() - {row["suite"] for row in rows}:
            log = directory / (name + ".log")
            log.write_text("Cancelled before execution.")
            rows.append(dict(suite=name, commit=commit, result="cancelled", tests=0, seconds=0,
                             digest=None, run="cancelled", log=str(log)))
    summary(directory, commit, rows, sums)
    return int(len(rows) != len(suites) or any(row["result"] != "pass" for row in rows))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tier", choices=["change", "candidate", "nightly"], default="change")
    parser.add_argument("--since", help="compare this Git revision to the working tree")
    parser.add_argument("--suite", action="append", default=[])
    parser.add_argument("--final", action="store_true")
    parser.add_argument("--rerun", action="store_true")
    parser.add_argument("--list", action="store_true")
    parser.add_argument("--jobs", type=int, choices=[1, 2, 3], default=2)
    parser.add_argument("--lanes", type=int, choices=[1, 2, 3], default=2)
    parser.add_argument("--results", type=Path, default=Path.home() / ".local/state/mellow/checks")
    parser.add_argument("--artifact", action="append", default=[], metavar="NAME=PATH")
    args = parser.parse_args()
    if args.final and (args.suite or args.since or args.tier != "change"):
        parser.error("--final always runs every change, matcher, candidate and release suite")
    os.chdir(ROOT)
    config = json.loads(CONFIG.read_text())
    suites = expand(config)
    paths = None
    if args.since:
        paths = []
        for cmd in [["diff", "--no-renames", "--name-only", args.since, "--"],
                    ["ls-files", "--others", "--exclude-standard"]]:
            changed = sp.check_output(["git", cmd[0], "-z", *cmd[1:]])
            paths.extend(filter(None, os.fsdecode(changed).split("\0")))
    chosen, unknown = select(suites, "final" if args.final else args.tier, paths)
    if args.suite:
        if missing := set(args.suite) - suites.keys():
            parser.error("Unknown suites " + ", ".join(sorted(missing)))
        chosen = {name: suites[name] for name in args.suite}
    if not chosen:
        parser.error("No suites selected")
    if args.list:
        for name, spec in chosen.items():
            print(name, spec["tier"], spec["platform"], spec["memory"], spec["command"])
        return 0
    args.results = args.results.resolve()
    if args.results.is_relative_to(ROOT) or args.results.is_relative_to("/tmp"):
        parser.error("Keep results outside the source tree and off /tmp.")
    args.results.mkdir(parents=True, mode=0o700, exist_ok=True)
    disk(args.results)
    directory = Path(tempfile.mkdtemp(dir=args.results, prefix=time.strftime("%Y%m%d-%H%M%S-")))
    signal.signal(signal.SIGTERM, lambda *_: STOP.set())
    scopes()
    with tempfile.TemporaryDirectory(dir=disk(), prefix="mr-") as work:
        return verify(args, config, chosen, args.final or args.rerun or unknown or args.tier == "nightly", directory, Path(work))


if __name__ == "__main__":
    sys.exit(main())
