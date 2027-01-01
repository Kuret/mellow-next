"""Disk-backed scratch space and per-job memory limits for Linux release checks."""

import functools
import os
import signal
import subprocess as sp
import sys
import tempfile
import threading
import time
import uuid
from pathlib import Path

GIB = 1024**3
STOP = threading.Event()


def available():
    for line in Path("/proc/meminfo").read_text().splitlines():
        if line.startswith("MemAvailable:"):
            return int(line.split()[1]) * 1024
    raise RuntimeError("No MemAvailable reading")


def fits(gib, reserved=0, reader=available):
    return reader() >= (12 + reserved + gib) * GIB


def disk():
    path = Path(os.environ.get("MELLOW_CHECK_TMP", "/var/tmp")).resolve(strict=True)
    if path.is_relative_to("/tmp") or sp.check_output(
        ["stat", "-f", "-c", "%T", path], text=True
    ).strip() in {"tmpfs", "ramfs"}:
        raise ValueError(f"Choose disk storage for MELLOW_CHECK_TMP ({path})")
    return path


@functools.cache
def scopes():
    try:
        return sp.run(
            ["systemd-run", "--user", "--scope", "--quiet", "-p", "MemoryMax=1G",
             sys.executable, __file__, "probe"], timeout=10,
        ).returncode == 0
    except (OSError, sp.TimeoutExpired):
        return False


def execute(command, log, gib, env=None, timeout=3600):
    """Return status and the entire scope's high water mark, including grandchildren."""
    unit = "mellow-check-" + uuid.uuid4().hex + ".scope"
    limit = scopes()
    with tempfile.TemporaryDirectory(dir=disk(), prefix="mc-") as work, log.open("w") as out:
        peak = Path(work) / "peak"
        if limit:
            command = [
                "systemd-run", "--user", "--scope", "--quiet", "--unit", unit,
                "-p", f"MemoryMax={gib}G", sys.executable, __file__, peak, *command,
            ]
        else:
            print("No memory scopes. Using admission control only.", file=sys.stderr)
        if STOP.is_set() or not fits(gib):
            print("Cancelled or less than 12 GiB would remain available.", file=out)
            return 125, None
        child = sp.Popen(
            command, start_new_session=True, stdout=out, stderr=sp.STDOUT,
            env={**os.environ, **(env or {}), "TMPDIR": work, "MELLOW_CHECK_TMP": work,
                 "PYTHONDONTWRITEBYTECODE": "1"},
        )
        end = time.monotonic() + timeout
        try:
            while child.poll() is None:
                if STOP.wait(0.25) or time.monotonic() >= end:
                    print("Cancelled or timed out.", file=out)
                    return 124, None
            return child.returncode, int(peak.read_text()) if peak.exists() else None
        finally:
            # Sway and Wine can leave descendants after their parent exits.
            if limit:
                sp.run(["systemctl", "--user", "stop", unit], stderr=sp.DEVNULL, timeout=20)
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            child.wait()


if __name__ == "__main__":
    group = Path("/proc/self/cgroup").read_text().rpartition(":")[2].strip()
    folder = Path("/sys/fs/cgroup" + group)
    if sys.argv[1] == "probe":
        raise SystemExit(int((folder / "memory.max").read_text()) != GIB)
    result = sp.run(sys.argv[2:])
    if (folder / "memory.peak").exists():
        Path(sys.argv[1]).write_text((folder / "memory.peak").read_text())
    raise SystemExit(result.returncode)
