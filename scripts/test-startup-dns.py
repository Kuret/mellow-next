#!/usr/bin/env python3
"""Record startup DNS lookups from a packaged Linux engine check on loopback only."""

import argparse
import os
import socket
import subprocess
import tempfile
import time
from pathlib import Path

# The region service, sponsored tiles and add-on catalog are unnecessary for
# Mellow's chrome. Do not treat security data or filter updates as ads.
UNEXPECTED = {
    "location.services.mozilla.com",
    "ads.mozilla.org",
    "services.addons.mozilla.org",
}
CONTROL = "mellow-resolver-check.invalid"


def question(data):
    """Only plain single-question queries from the test resolver are supported."""
    if len(data) < 17 or data[2] & 0xF8 or data[4:6] != b"\0\1":
        return None
    labels = []
    end = 12
    while end < len(data) and data[end]:
        size = data[end]
        if size > 63 or end + size >= len(data):
            return None
        end += 1
        label = data[end : end + size]
        if not label.replace(b"-", b"").isalnum():
            return None
        labels.append(label.decode("ascii").lower())
        end += size
    if not labels or end + 5 > len(data) or end - 12 >= 255:
        return None
    # Return NXDOMAIN. Never forward a request, even for the control name.
    reply = data[:2] + b"\x81\x83\0\1" + bytes(6) + data[12 : end + 5]
    return ".".join(labels), reply


def isolate(uid, gid):
    if not uid:
        raise SystemExit("Run this test as an unprivileged user.")
    if not hasattr(os, "unshare"):
        raise SystemExit("The DNS check needs Linux with Python 3.12 or later.")
    before = os.readlink("/proc/self/ns/net")
    os.unshare(os.CLONE_NEWUSER | os.CLONE_NEWNET)
    if os.readlink("/proc/self/ns/net") == before or socket.if_nameindex() != [
        (1, "lo")
    ]:
        raise SystemExit("The DNS check needs a network namespace with only loopback.")
    Path("/proc/self/uid_map").write_text(f"0 {uid} 1\n")
    Path("/proc/self/setgroups").write_text("deny\n")
    Path("/proc/self/gid_map").write_text(f"0 {gid} 1\n")
    subprocess.run(["ip", "link", "set", "lo", "up"], check=True)


def sandbox(package, root, uid, gid):
    args = [
        "bwrap",
        "--clearenv",
        "--unshare-all",
        "--share-net",
        "--uid",
        str(uid),
        "--gid",
        str(gid),
        "--new-session",
        "--die-with-parent",
        "--hostname",
        "mellow-startup",
        "--ro-bind",
        "/usr",
        "/usr",
        "--ro-bind",
        "/sys",
        "/sys",
        "--ro-bind",
        "/etc/fonts",
        "/etc/fonts",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--tmpfs",
        "/tmp",
        "--tmpfs",
        "/run",
        "--dir",
        "/tmp/home",
        "--dir",
        "/run/test",
        "--ro-bind",
        str(package),
        "/kit",
        "--chdir",
        "/tmp",
        "--setenv",
        "XDG_RUNTIME_DIR",
        "/run/test",
        "--setenv",
        "HOME",
        "/tmp/home",
        "--setenv",
        "PATH",
        "/usr/bin:/bin",
        "--setenv",
        "LANG",
        "C.UTF-8",
    ]
    for path in (Path("/bin"), Path("/lib"), Path("/lib64")):
        if path.is_symlink():
            args.extend(["--symlink", str(path.readlink()), str(path)])
        elif path.exists():
            args.extend(["--ro-bind", str(path), str(path)])
    for name, contents in {
        "resolv.conf": "nameserver 127.0.0.1\noptions timeout:1 attempts:1\n",
        "nsswitch.conf": "hosts: files dns\n",
        "hosts": "127.0.0.1 localhost\n127.0.1.1 mellow-startup\n::1 localhost\n",
    }.items():
        (root / name).write_text(contents)
        args.extend(["--ro-bind", str(root / name), "/etc/" + name])
    return args


def run(dns, command, timeout):
    deadline = time.monotonic() + timeout
    names = set()
    with subprocess.Popen(command) as process:
        try:
            while process.poll() is None:
                if time.monotonic() >= deadline:
                    raise TimeoutError("The offline engine check timed out.")
                try:
                    data, peer = dns.recvfrom(4096)
                except TimeoutError:
                    continue
                request = question(data)
                if request:
                    name, reply = request
                    names.add(name)
                    dns.sendto(reply, peer)
        finally:
            if process.poll() is None:
                process.kill()
    return process.returncode, names


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path, help="unpacked Mellow-Next directory")
    package = parser.parse_args().package.resolve(strict=True)
    for name in ("mellow-desktop", "gecko/firefox", "cef-ubo/mellowcef"):
        if not (package / name).is_file():
            raise SystemExit(f"The Linux package is missing {name}.")
    uid, gid = os.getuid(), os.getgid()
    isolate(uid, gid)
    with (
        tempfile.TemporaryDirectory() as work,
        socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as dns,
    ):
        dns.bind(("127.0.0.1", 53))
        dns.settimeout(0.1)
        args = sandbox(package, Path(work), uid, gid)
        code, control = run(dns, [*args, "getent", "hosts", CONTROL], 10)
        if code != 2 or control != {CONTROL}:
            raise SystemExit("The test resolver did not receive the control lookup.")
        code, names = run(dns, [*args, "/kit/mellow-desktop", "--check-renderers"], 180)
    for name in sorted(names):
        print("DNS", name)
    if code:
        raise SystemExit(f"The renderer check exited with status {code}.")
    blocked = unexpected(names)
    if blocked:
        raise SystemExit(
            "Unexpected startup lookups for " + ", ".join(sorted(blocked)) + "."
        )


def unexpected(names):
    return {
        name
        for name in names
        if any(name == host or name.endswith("." + host) for host in UNEXPECTED)
    }


if __name__ == "__main__":
    main()
