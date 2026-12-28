"""Run the foreground launcher against the real relay and a local Serve stand-in."""

import importlib.util
import os
import re
import shutil
import socket
import subprocess as sp
import sys
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TAILSCALE = """#!/usr/bin/env bash
set -eu
case "$*" in
    "status --json")
        printf '{"BackendState":"Running","Self":{"DNSName":"%s.test.ts.net."}}' "${DNS:-test}"
        ;;
    "serve status --json") echo "$STATUS" ;;
    "serve --https=17455 unix:"*)
        printf '%s' "${3#unix:}" > "$CAPTURE"
        exec sleep 45
        ;;
    *) exit 30 ;;
esac
"""


@unittest.skipUnless(
    sys.platform.startswith("linux") and shutil.which("jq") and shutil.which("flock"),
    "Linux launcher requires jq and flock",
)
class PersonalRelay(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        sp.run(
            ["cargo", "build", "--locked", "-q", "-p", "mellow-relay"],
            cwd=ROOT,
            check=True,
        )

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.program = self.root / "mellow-sync"
        shutil.copy(ROOT / "scripts/mellow-sync", self.program)
        (self.root / "mellow-relay").symlink_to(ROOT / "target/debug/mellow-relay")
        mock = self.root / "tailscale"
        mock.write_text(TAILSCALE)
        mock.chmod(0o700)
        self.state = self.root / "private relay"
        self.path = self.root / "socket"
        self.env = {
            "HOME": str(self.root),
            "MELLOW_RELAY_HOME": str(self.state),
            "PATH": f"{self.root}:{os.environ['PATH']}",
            "CAPTURE": str(self.path),
            "STATUS": "{}",
        }

    def invoke(self, *args, fail=False, **env):
        result = sp.run(
            [self.program, *args],
            check=False,
            env=self.env | env,
            timeout=10,
            capture_output=True,
        )
        self.assertNotIn(b"mellow-setup-v1:", result.stdout + result.stderr)
        self.assertEqual(result.returncode == 0, not fail, result.stderr)
        return result.stdout

    def test_explicit_setup_and_port_checks(self):
        self.invoke("devices", fail=True)
        for port in ["443", "1023", "-22", "65536", "1234/"]:
            self.invoke("init", port, fail=True)
        for status in [
            '{"Foreground":{"other":{"TCP":{"17455":{}}}}}',
            '{"AllowFunnel":{"test.test.ts.net:17455":true}}',
            "[]",
            "bad status",
        ]:
            self.invoke("init", "17455", STATUS=status, fail=True)
        self.assertFalse(self.state.exists())
        self.state.mkdir(mode=0o755)
        self.state.chmod(0o755)
        self.invoke("init", fail=True)
        self.state.chmod(0o700)
        note = self.state / "preserve"
        note.write_text("unchanged")
        self.invoke("init", fail=True)
        self.assertEqual(note.read_text(), "unchanged")
        note.unlink()
        self.invoke("init", STATUS='{"TCP":{"443":{}}}')
        self.assertEqual(
            (self.state / "endpoint").read_text().strip(),
            "wss://test.test.ts.net:9445/v1/live",
        )
        self.invoke("init", fail=True)
        self.invoke("reissue", DNS="different", fail=True)
        self.invoke("reissue")
        codes = list(self.state.glob("setup-code*.txt"))
        self.assertEqual(len(codes), 2)
        self.assertFalse(codes[0].read_bytes() == codes[1].read_bytes())
        for path in self.state.iterdir():
            self.assertEqual(path.stat().st_mode & 0o077, 0)
        self.assertFalse(self.path.exists())

    def test_serve_stops_its_own_temporary_proxy(self):
        self.invoke("init", "17455")
        self.invoke("serve", DNS="different", fail=True)
        self.invoke("serve", STATUS='{"TCP":{"17455":{}}}', fail=True)
        self.assertFalse(self.path.exists())
        server = sp.Popen([self.program, "serve"], env=self.env, stdout=sp.DEVNULL)
        try:
            for _ in range(100):
                self.assertIsNone(server.poll())
                if self.path.is_file() and self.path.stat().st_size:
                    break
                time.sleep(0.05)
            path = Path(self.path.read_text())
            self.assertTrue(path.is_socket())
            self.invoke("serve", fail=True)
            self.assertIn(b"DEVICE", self.invoke("devices"))
            snapshot = self.root / "backup file.sqlite"
            self.invoke("backup", snapshot)
            self.invoke("backup", snapshot, fail=True)
            self.assertIn(
                b"Verified",
                self.invoke("verify", snapshot, MELLOW_RELAY_HOME="/absent"),
            )
            with socket.socket(socket.AF_UNIX) as sock:
                sock.settimeout(3)
                sock.connect(str(path))
                sock.sendall(
                    b"GET / HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n"
                )
                self.assertIn(b"404", sock.recv(400))
        finally:
            server.terminate()
            self.assertEqual(server.wait(timeout=5), 0)
        self.assertFalse(path.parent.exists())

    def test_direct_command_keeps_the_setup_code_out_of_pipes(self):
        (self.root / "tailscale").write_text("#!/bin/sh\nexit 42\n")
        first = self.invoke("init-direct", "sync.example")
        self.assertIn(b"sync.example:8443\nServer ID ", first)
        self.assertFalse(self.invoke("qr", fail=True))
        self.invoke("init-direct", "sync.example", fail=True)
        self.assertEqual(self.invoke("reissue"), first)
        self.assertFalse(self.invoke("qr", fail=True))
        self.invoke("serve", MELLOW_LISTEN="invalid", fail=True)
        self.assertFalse(self.path.exists())

    @unittest.skipUnless(
        shutil.which("zbarimg") and importlib.util.find_spec("pexpect"),
        "Requires a terminal driver and QR decoder",
    )
    def test_scan_the_terminal_after_reissuing(self):
        import pexpect

        self.invoke("init-direct", "sync.example")
        self.invoke("reissue")
        child = pexpect.spawn(
            str(self.program), ["qr"], env=self.env, dimensions=(60, 110), timeout=5
        )
        try:
            child.expect_exact(b"Press Enter")
            screen = child.before
            child.sendline()
            child.expect_exact(b"\x1b[?1049l")
            child.expect(pexpect.EOF)
        except pexpect.ExceptionPexpect:
            self.fail("The QR screen did not open or close.")
        finally:
            child.close(force=True)
        self.assertEqual(child.exitstatus, 0)
        self.assertIn(b"sync.example:8443", screen)
        self.assertNotIn(b"mellow-setup-v1:", screen)
        # Reconstruct the two vertical modules in each terminal cell and
        # scan with a separate decoder. No test QR is printed or saved.
        rows = re.findall(r"\x1b\[30;107m([ ▄▀█]+)\x1b\[0m", screen.decode())
        self.assertGreater(len(rows), 20)
        image = bytearray(f"P5\n{len(rows[0]) * 5} {len(rows) * 10}\n255\n".encode())
        for row in rows:
            for dark in ("▀█", "▄█"):
                stripe = b"".join(
                    (b"\x00" if ch in dark else b"\xff") * 5 for ch in row
                )
                image.extend(stripe * 5)
        code = sp.run(
            ["zbarimg", "--quiet", "--raw", "--nodbus", "-"],
            input=image,
            capture_output=True,
            check=True,
        ).stdout
        self.assertTrue(
            code.strip() == (self.state / "setup-code.txt").read_bytes().strip()
        )
