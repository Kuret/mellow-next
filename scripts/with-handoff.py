#!/usr/bin/env python3
"""Exercise a silent network change inside a new loopback-only Linux namespace."""

import os
import socket
import subprocess as sp
import sys
from pathlib import Path


def checked(*args, lines=None):
    return sp.check_output(args, input=lines, text=True)


def namespaces():
    return [os.readlink(f"/proc/self/ns/{kind}") for kind in ("user", "net")]


def isolated(original):
    # Capture both IDs before unshare. The new user namespace may no
    # longer have permission to inspect the caller's /proc entries.
    if any(old == new for old, new in zip(original, namespaces(), strict=True)):
        raise RuntimeError("The handoff test needs its own user and network namespaces.")
    links = checked("ip", "-o", "link").splitlines()
    if len(links) != 1 or links[0].split()[1] != "lo:":
        raise RuntimeError("The handoff test needs an isolated loopback interface.")


def flows(rows, port, count):
    if count not in (2, 5) or not 1024 <= port <= 65535:
        raise ValueError("Use 2 or 5 browsers and a relay port from 1024 to 65535.")
    ports = set()
    for row in rows:
        origin, dest = row.split()[2:4]
        host, source = origin.rsplit(":", 1)
        if dest != f"127.0.0.1:{port}" or host != "127.0.0.1" or not 1024 <= int(source) <= 65535:
            raise ValueError("Expected local test connections only.")
        ports.add(int(source))
    if len(ports) != count:
        raise RuntimeError("Expected one relay connection per browser.")
    return [(a, b) for p in sorted(ports) for a, b in ((p, port), (port, p))]


def simulate(command, port, count, number):
    if command == "hold":
        rows = checked("ss", "-nt4H", "state", "established", "dport", str(port))
        # Existing TCP flows go silent in both directions. The new sockets
        # opened after the address change are unaffected.
        checked(
            "nft", "-f", "-",
            lines="".join(
                f"add rule ip mellow tx tcp sport {a} tcp dport {b} counter drop\n"
                for a, b in flows(rows.splitlines(), port, count)
            ),
        )
    elif command == "change":
        checked("ip", "address", "add" if number % 2 == 0 else "del", "192.0.2.1/32", "dev", "lo")
    else:
        stats = checked("nft", "list", "chain", "ip", "mellow", "tx")
        if not any(
            "counter packets " in line and "counter packets 0 " not in line
            for line in stats.splitlines()
        ):
            raise RuntimeError("The test did not drop any relay packets.")
        checked("nft", "flush", "chain", "ip", "mellow", "tx")


def run(original, stage, command):
    isolated(original)
    checked("ip", "link", "set", "lo", "up")
    checked(
        "nft", "-f", "-",
        lines="add table ip mellow\nadd chain ip mellow tx { type filter hook output priority filter; }\n",
    )
    sequence = ("hold", "change", "restore")
    step = 0
    with socket.socket(socket.AF_UNIX) as control:
        # Use a relative socket name even if the output path is very long.
        cwd = Path.cwd()
        os.chdir(stage)
        control.bind("route.sock")
        os.chdir(cwd)
        control.listen(1)
        control.settimeout(0.2)
        # Keep the read-only files that the display wrapper passes to bwrap.
        with sp.Popen(command, close_fds=False) as child:
            try:
                while child.poll() is None:
                    try:
                        connection, _ = control.accept()
                    except TimeoutError:
                        continue
                    with connection:
                        connection.settimeout(3)
                        line = connection.makefile("rb").readline(48)
                        operation, port, count = line.decode("ascii").split()
                        if operation != sequence[step % 3]:
                            raise RuntimeError("Unexpected handoff test step.")
                        simulate(operation, int(port), int(count), step // 3)
                        connection.sendall(b"ok")
                        step += 1
                if child.returncode:
                    raise SystemExit(child.returncode)
                if step == 0 or step % 3:
                    raise RuntimeError("The handoff test did not complete.")
            finally:
                if child.poll() is None:
                    child.terminate()


if __name__ == "__main__":
    # Always start by unsharing. There is no command-line option for
    # running the link setup in the original network namespace.
    child = (
        "import runpy,sys; "
        "runpy.run_path(sys.argv[1])['run'](sys.argv[2:4], sys.argv[4], sys.argv[5:])"
    )
    os.execvp("unshare", [
        "unshare", "--user", "--map-current-user", "--net", "--keep-caps",
        sys.executable, "-c", child, __file__, *namespaces(), *sys.argv[1:],
    ])
