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

    def check_service(self, content):
        # The real unit parser runs against private directories. Do not
        # reload the user manager or install anything on the test host.
        self.assertIn(b"Restart=always\n", content)
        self.assertIn(b"UMask=0077\n", content)
        self.assertIn(b"NoNewPrivileges=yes\n", content)
        self.assertIn(b"WantedBy=default.target", content)
        self.assertNotIn(b"setup-code", content)
        self.assertNotIn(b"relay.key", content)
        self.assertNotIn(b"wss://", content)
        self.assertEqual(content.count(b"ExecStart="), 1)
        if shutil.which("systemd-analyze"):
            unit = self.root / "mellow-test.service"
            unit.write_bytes(content)
            sp.run(
                ["systemd-analyze", "--user", "verify", unit],
                env=self.env
                | {
                    "SYSTEMD_UNIT_PATH": f"{self.root}:/usr/lib/systemd/user:/lib/systemd/user",
                    "XDG_RUNTIME_DIR": str(self.root),
                    "XDG_CONFIG_HOME": str(self.root / ".config"),
                },
                check=True,
                capture_output=True,
                timeout=8,
            )

    def test_tailscale_service_uses_the_installer_link_after_an_upgrade(self):
        self.invoke("init", "17455")
        self.invoke("service-unit", "127.0.0.1:17455", fail=True)
        self.assertFalse(self.invoke("service-unit", "x", "y", fail=True))
        for command in ("server-code", "server-qr", "renew-direct"):
            self.assertFalse(self.invoke(command, fail=True))
        alias = self.root / 'install %h $HOME "bin"'
        alias.mkdir()
        (alias / "mellow-sync").symlink_to(self.program)
        (alias / "mellow-relay").symlink_to(self.root / "mellow-relay")
        self.program = alias / "mellow-sync"
        unit = self.invoke("service-unit", DNS="different", STATUS="bad")
        self.check_service(unit)
        self.assertIn(f'Environment="MELLOW_RELAY_HOME={self.state}"\n'.encode(), unit)
        self.assertIn(
            rb'install %%h $HOME \"bin\"/mellow-sync" serve --tailscale', unit
        )
        self.assertNotIn(b"/target/debug", unit)
        self.assertFalse(self.path.exists())

    def test_direct_service_pins_the_listener_and_never_uses_an_ambient_address(self):
        self.invoke("init-direct", "sync.example")
        state = self.root / 'saved %h and $HOME "data"'
        self.state.rename(state)
        self.env.update(MELLOW_RELAY_HOME=str(state), MELLOW_LISTEN="0.0.0.0:8443")
        self.invoke("serve", "--tailscale", fail=True)
        before = {p.name: p.read_bytes() for p in state.iterdir()}
        self.assertFalse(self.invoke("service-unit", fail=True))
        for bad in [
            "127.0.0.1:0",
            "bogus",
            "[::1]:65536",
            "127.0.0.1:1\nExecStart=/bin/true",
        ]:
            self.assertFalse(self.invoke("service-unit", bad, fail=True))
        unit = self.invoke("service-unit", "[::1]:18312")
        self.check_service(unit)
        self.assertIn(rb'mellow-relay" serve-direct "', unit)
        self.assertIn(rb'saved %%h and $HOME \"data\"" [::1]:18312', unit)
        self.assertNotIn(b"0.0.0.0", unit)
        self.assertNotIn(b"mellow-sync", unit)
        self.assertTrue(before == {p.name: p.read_bytes() for p in state.iterdir()})
        bad = self.root / "private\nExecStart=foo"
        state.rename(bad)
        self.assertFalse(
            self.invoke(
                "service-unit", "127.0.0.1:18312", fail=True, MELLOW_RELAY_HOME=bad
            )
        )

    def test_bare_service_command_can_find_the_stable_direct_relay_in_path(self):
        self.invoke("init-direct", "sync.example:18443")
        command = ["mellow-relay", "service-unit", self.state, "127.0.0.1:18443"]
        result = sp.run(
            command, env=self.env, check=True, capture_output=True, timeout=5
        )
        self.assertEqual(result.stdout, self.invoke("service-unit", "127.0.0.1:18443"))
        self.assertIn(str(self.root / "mellow-relay").encode(), result.stdout)
        key = self.state / "relay.key"
        key.rename(self.root / "old-key")
        key.symlink_to(self.root / "old-key")
        self.assertFalse(self.invoke("service-unit", "127.0.0.1:18443", fail=True))

    def test_daily_copy_directory_is_explicit_in_both_kinds_of_unit(self):
        target = self.root / 'archive %u "$HOME"'
        target.mkdir(mode=0o700)
        for direct in [False, True]:
            with self.subTest(direct=direct):
                self.env["MELLOW_RELAY_HOME"] = str(self.root / f"home-{direct}")
                if direct:
                    self.invoke("init-direct", "sync.example")
                    command = ["service-unit", "[::1]:18312"]
                else:
                    self.invoke("init", "17455")
                    command = ["service-unit"]
                self.assertNotIn(b"--daily-backups", self.invoke(*command))
                self.invoke(*command, "--daily-backups", "relative", fail=True)
                bad = self.root / "private\npath"
                bad.mkdir(mode=0o700, exist_ok=True)
                self.invoke(*command, "--daily-backups", bad, fail=True)
                self.invoke("list-backups", bad, fail=True)
                self.invoke(*command, "--daily-backups", target / "missing", fail=True)
                unit = self.invoke(*command, "--daily-backups", target)
                self.check_service(unit)
                self.assertIn(rb'--daily-backups "', unit)
                self.assertIn(rb'archive %%u \"$HOME\""', unit)
        self.assertEqual(list(target.iterdir()), [])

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
        daily = self.root / "backup folder"
        daily.mkdir(mode=0o700)
        server = sp.Popen(
            [self.program, "serve", "--daily-backups", daily],
            env=self.env,
            stdout=sp.DEVNULL,
            stderr=sp.DEVNULL,
        )
        try:
            for _ in range(100):
                self.assertIsNone(server.poll())
                if (
                    self.path.is_file()
                    and self.path.stat().st_size
                    and any(daily.glob("*/backups.json"))
                ):
                    break
                time.sleep(0.05)
            self.assertEqual(len(list(daily.glob("*/backups.json"))), 1)
            self.assertEqual(list(daily.glob("*/*.sqlite")), [])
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
        for command in ("server-code", "server-qr", "renew-direct"):
            self.assertFalse(self.invoke(command, fail=True))
            self.assertFalse(self.invoke(command, "x", "y", fail=True))
        self.assertEqual(self.invoke("reissue"), first)
        self.assertFalse(self.invoke("qr", fail=True))
        self.invoke("serve", MELLOW_LISTEN="invalid", fail=True)
        self.assertFalse(self.path.exists())

    @unittest.skipUnless(
        shutil.which("zbarimg") and importlib.util.find_spec("pexpect"),
        "Requires a terminal driver and QR decoder",
    )
    def test_scan_the_terminal_after_reissuing(self):
        self.invoke("init-direct", "sync.example")
        self.invoke("reissue")
        screen, code = self.scan("qr")
        self.assertIn(b"sync.example:8443", screen)
        self.assertTrue(
            code.strip() == (self.state / "setup-code.txt").read_bytes().strip()
        )

    @unittest.skipUnless(
        shutil.which("zbarimg") and importlib.util.find_spec("pexpect"),
        "Requires a terminal driver and QR decoder",
    )
    def test_change_the_server_key_with_an_earlier_device_still_offline(self):
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            host = f"127.0.0.1:{sock.getsockname()[1]}"
        label = self.invoke("init-direct", host)
        old_id = label.split(b"Server ID ")[1].splitlines()[0].decode()
        server = sp.Popen(
            [self.program, "serve"],
            env=self.env | {"MELLOW_LISTEN": host},
            stdout=sp.DEVNULL,
        )
        try:
            for _ in range(100):
                self.assertIsNone(server.poll())
                with socket.socket() as sock:
                    if not sock.connect_ex(("127.0.0.1", int(host.split(":")[1]))):
                        break
                time.sleep(0.05)
            else:
                self.fail("The test relay did not start.")
            env = dict(os.environ)
            env.pop("MELLOW_DRILL_SNAPSHOT", None)
            env["MELLOW_DISPOSABLE_SETUP"] = str(self.state / "setup-code.txt")
            sp.run(
                [
                    "cargo",
                    "test",
                    "--locked",
                    "-p",
                    "mellow-sync",
                    "--test",
                    "devices",
                    "--",
                    "personal_https_round_trip",
                    "--exact",
                    "--ignored",
                ],
                cwd=ROOT,
                env=env,
                check=True,
                capture_output=True,
                timeout=180,
            )
            before = self.invoke("devices")
            self.assertIn(b"Active", before)
            self.invoke("renew-direct")
            self.invoke("renew-direct", "moved.example:443")
            self.assertIsNone(server.poll())
            self.assertEqual(self.invoke("devices"), before)
            self.assertFalse(self.invoke("server-qr", old_id, fail=True))
            current = self.invoke("server-code")
            earlier = self.invoke("server-code", old_id)
            self.assertTrue(earlier.startswith(b"mellow-server-v1:"))
            self.assertNotEqual(current, earlier)
            screen, read = self.scan("server-qr", old_id)
            self.assertIn(old_id.encode(), screen)
            self.assertIn(b"moved.example", screen)
            self.assertEqual(read.strip(), earlier.strip())
        finally:
            server.terminate()
            self.assertEqual(server.wait(timeout=5), 0)

    def scan(self, *args):
        import pexpect

        child = pexpect.spawn(
            str(self.program), list(args), env=self.env, dimensions=(60, 110), timeout=5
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
        return screen, code
