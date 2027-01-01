"""Disk-backed scratch space and per-job memory limits for Linux release checks."""

import contextlib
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
    raise RuntimeError("Could not read MemAvailable from /proc/meminfo.")


def fits(gib, reserved=0, reader=available):
    return reader() >= (12 + reserved + gib) * GIB


def disk(path=None):
    path = Path(path or os.environ.get("MELLOW_CHECK_TMP", "/var/tmp")).resolve(strict=True)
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


class HeavyJobs:
    """One advisory lock per runner. Concurrent lanes share the reservation."""

    def __init__(self, path="/var/tmp/mellow-heavy.lock"):
        self.path = path
        self.guard = threading.Lock()
        self.users = 0

    @contextlib.contextmanager
    def hold(self):
        with self.guard:
            if not self.users:
                self.file = open(self.path, "a")
                # The kernel serves waiters in turn. Polling would lose every
                # turn to them. The child locks our open file, and a stop can
                # end its wait.
                fd = self.file.fileno()
                with sp.Popen(["flock", str(fd)], pass_fds=[fd]) as waiter:
                    while waiter.poll() is None:
                        if STOP.wait(0.1):
                            waiter.kill()
                            break
                if waiter.returncode and not STOP.is_set():
                    raise RuntimeError(f"Could not lock {self.path}")
            self.users += 1
        try:
            yield
        finally:
            with self.guard:
                self.users -= 1
                if not self.users:
                    self.file.close()


def environment(work, overrides):
    # Do not let a local engine path or a test filter replace a declared input.
    env = {k: v for k, v in os.environ.items()
           if not k.startswith(("MELLOW_", "PYTHONOPTIMIZE", "RUST_TEST_"))}
    return {**env, **(overrides or {}), "TMPDIR": work, "MELLOW_CHECK_TMP": work,
            "PYTHONDONTWRITEBYTECODE": "1", "CARGO_BUILD_JOBS": "4"}


def job_command(command, work, overrides):
    # WebKitGTK creates /var/tmp as a symlink inside its sandbox. If the
    # helper's home is there, mounting it first makes that symlink fail.
    # Give this job a private view of the same disk-backed scratch space.
    if (overrides or {}).get("MELLOW_WEBKIT") and Path(work).is_relative_to("/var/tmp"):
        command = [
            "bwrap", "--die-with-parent", "--dev-bind", "/", "/", "--bind", work, "/tmp",
            "--setenv", "TMPDIR", "/tmp", "--setenv", "MELLOW_CHECK_TMP", "/tmp",
            "--", *command,
        ]
    return command


def execute(command, log, gib, env=None, timeout=3600, coordinator=False):
    """Return status and the entire scope's high water mark, including grandchildren."""
    unit = "mellow-check-" + uuid.uuid4().hex + ".scope"
    # The coordinator waits for its own per-lane scopes and handles SIGTERM.
    limit = not coordinator and scopes()
    with tempfile.TemporaryDirectory(dir=disk(), prefix="") as work, log.open("w") as out:
        command = job_command(command, work, env)
        peak = Path(work) / "peak"
        if limit:
            command = [
                "systemd-run", "--user", "--scope", "--quiet", "--unit", unit,
                "-p", f"MemoryMax={gib}G", sys.executable, __file__, peak, *command,
            ]
        elif not coordinator:
            print("No systemd user scopes. Checking available memory before each job.", file=sys.stderr)
        if STOP.is_set() or not fits(gib):
            print("Cancelled, or starting this job would leave less than 12 GiB available.", file=out)
            return 125, None
        child = sp.Popen(
            command, start_new_session=True, stdout=out, stderr=sp.STDOUT,
            env=environment(work, env),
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
            if coordinator and child.poll() is None:
                child.terminate()
                with contextlib.suppress(sp.TimeoutExpired):
                    child.wait(timeout=45)
            if limit:
                with contextlib.suppress(sp.TimeoutExpired, OSError):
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
