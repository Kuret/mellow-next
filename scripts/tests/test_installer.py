import io
import os
import runpy
import shutil
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path

builder = runpy.run_path(
    str(Path(__file__).resolve().parents[1] / "relay-installer.py")
)
BASE = "https://sync.example.org:9444/preview/server"
TOOLS = ["mellow-relay", "mellow-rescue", "mellow-sync", "mellow-relay-update"]


class RelayInstaller(unittest.TestCase):
    def setUp(self):
        tree = tempfile.TemporaryDirectory()
        self.addCleanup(tree.cleanup)
        self.root = Path(tree.name)
        self.home = self.root / "test home"
        self.dest = self.home / ".local/bin"
        self.current = self.dest / ".mellow-next-relay/current"
        self.release = self.root / "static files"
        self.release.mkdir()
        self.mock("uname", '[ "$1" = -m ] && echo "$CPU" || echo Linux')
        self.mock(
            "curl",
            f"""while [ "$1" != -o ]; do shift; done
[ "$3" = "{BASE}/${{3##*/}}" ] && [ "$#" = 3 ] || exit 1
cp "$TEST_ARCHIVES/${{3##*/}}" "$2" """,
        )
        self.build("v1")

    def mock(self, name, body):
        path = self.root / name
        path.write_text("#!/bin/sh\nset -eu\n" + body + "\n")
        path.chmod(0o700)

    def small_path(self, *tools):
        for tool in tools:
            (self.root / tool).symlink_to(shutil.which(tool, path=os.defpath))
        return str(self.root)

    def build(self, version, missing=None, broken=None):
        for arch, name in builder["ARCHIVES"].items():
            with tarfile.open(self.release / name, "w:gz") as archive:
                for tool in TOOLS + ["PERSONAL-SYNC.md"]:
                    if tool == missing:
                        continue
                    data = f"#!/bin/sh\necho {arch}-{version}\nexit {int(tool == broken)}\n".encode()
                    info = tarfile.TarInfo(f"Mellow-Next-Relay/{tool}")
                    info.size = len(data)
                    info.mode = 0o700
                    archive.addfile(info, io.BytesIO(data))
        self.script = builder["installer"](self.release, BASE + "/")

    def install(self, *args, cpu="x86_64", success=True, path=None, **extra):
        result = subprocess.run(
            ["sh", "-s", "--", *args],
            check=False,
            env=dict(
                HOME=str(self.home),
                CPU=cpu,
                TEST_ARCHIVES=str(self.release),
                PATH=path or str(self.root) + os.pathsep + os.defpath,
                **extra,
            ),
            cwd=self.root,
            input=self.script,
            capture_output=True,
            timeout=10,
        )
        self.assertEqual(result.returncode == 0, success, result.stderr)
        return result

    def version(self, expected):
        for tool in TOOLS:
            self.assertEqual(
                subprocess.check_output([self.dest / tool], text=True).strip(), expected
            )

    def command(self):
        script, command = builder["bootstrap"](self.release, BASE + "/")
        self.assertEqual(self.script, script)
        self.assertEqual(len(command.splitlines()), 1)
        self.assertNotIn("@", command)
        installer = self.release / "install.sh"
        installer.write_bytes(script)
        self.script = (command + "\n").encode()
        return installer

    def verify_script(self, path=None):
        installer = self.command()
        folder = self.root / "temp with ' $HOME"
        folder.mkdir()
        original = installer.read_bytes()
        installer.write_bytes(b"echo unverified > unverified\n")
        result = self.install(TMPDIR=folder, path=path, success=False)
        self.assertIn(b"checksum mismatch", result.stderr)
        self.assertFalse((self.root / "unverified").exists())
        self.assertEqual(list(folder.iterdir()), [])
        self.assertFalse(self.dest.exists())
        installer.write_bytes(original)
        self.install(TMPDIR=folder, path=path)
        self.assertEqual(list(folder.iterdir()), [])
        self.version("X64-v1")

    def test_command_verifies_the_script_before_running_it(self):
        self.verify_script()

    def test_command_rejects_an_interrupted_download(self):
        self.command()
        self.mock("curl", 'cp "$TEST_ARCHIVES/install.sh" "$3"; exit 18')
        folder = self.root / "temp"
        folder.mkdir()
        result = self.install(TMPDIR=folder, success=False)
        self.assertIn(b"download failed", result.stderr)
        self.assertFalse(self.dest.exists())
        self.assertEqual(list(folder.iterdir()), [])

    def test_command_runs_with_wget_in_a_small_shell_environment(self):
        self.command()
        (self.root / "curl").unlink()
        self.small_path(
            "sh", "sha256sum", "mktemp", "mkdir", "pwd", "stat", "id",
            "tar", "gzip", "ln", "mv", "cmp", "readlink", "rm", "cp",
        )
        self.mock(
            "wget",
            f"""[ "$1" = -q ] && [ "$2" = -O ] && [ "$4" = "{BASE}/${{4##*/}}" ] || exit 1
cp "$TEST_ARCHIVES/${{4##*/}}" "$3" """,
        )
        self.install(cpu="aarch64", path=str(self.root))
        self.version("ARM64-v1")

    def test_command_verifies_the_script_with_only_openssl(self):
        path = self.small_path(
            "sh", "openssl", "mktemp", "mkdir", "pwd", "stat", "id",
            "tar", "gzip", "ln", "mv", "cmp", "readlink", "rm", "cp",
        )
        self.verify_script(path)

    def test_command_reports_a_missing_hash_tool(self):
        self.command()
        path = self.small_path("sh", "mktemp", "rm", "cp")
        result = self.install(path=path, success=False)
        self.assertIn(b"sha256sum or OpenSSL", result.stderr)
        self.assertFalse(self.dest.exists())

    def test_command_reports_a_missing_download_tool(self):
        self.command()
        (self.root / "curl").unlink()
        path = self.small_path("sh", "mktemp", "rm", "sha256sum")
        result = self.install(path=path, success=False)
        self.assertIn(b"curl or wget", result.stderr)
        self.assertFalse(self.dest.exists())

    def test_command_rejects_a_failed_wget_download(self):
        self.command()
        (self.root / "curl").unlink()
        self.small_path("sh", "sha256sum", "mktemp", "rm", "cp")
        self.mock("wget", 'cp "$TEST_ARCHIVES/install.sh" "$3"; exit 8')
        folder = self.root / "temp"
        folder.mkdir()
        result = self.install(TMPDIR=folder, path=str(self.root), success=False)
        self.assertIn(b"download failed", result.stderr)
        self.assertFalse(self.dest.exists())
        self.assertEqual(list(folder.iterdir()), [])

    def test_upgrades_all_tools_together_without_touching_data(self):
        self.install()
        self.version("X64-v1")
        old_release = self.current.resolve()
        marker = self.home / ".local/share/mellow-next/relay/relay.sqlite"
        marker.parent.mkdir(parents=True)
        marker.write_text("test data")
        self.install("--from", self.release)
        self.assertEqual(self.current.resolve(), old_release)
        self.build("v2")
        self.install()
        self.assertNotEqual(self.current.resolve(), old_release)
        self.version("X64-v2")
        self.assertEqual(marker.read_text(), "test data")
        self.assertTrue(old_release.is_dir())

    def test_adds_the_updater_to_a_previous_installation(self):
        self.install()
        for path in (self.dest, self.current.resolve()):
            (path / "mellow-relay-update").unlink()
        self.build("v2")
        self.install()
        self.version("X64-v2")

    def test_signed_switch_requires_the_original_active_release(self):
        self.install()
        releases = self.current.parent
        active = str(self.current.readlink())
        self.build("v2")
        wrong = "1" * 64
        self.install(success=False, MELLOW_UPDATE_PREVIOUS=wrong, MELLOW_UPDATE_ID="X64-v2")
        self.install(success=False, MELLOW_UPDATE_PREVIOUS=active, MELLOW_UPDATE_ID="X64-v3")
        self.install(success=False, MELLOW_UPDATE_PREVIOUS=active)
        lock = releases / ".switching"
        lock.mkdir()
        self.install(success=False)
        self.assertTrue(lock.is_dir())
        lock.rmdir()
        self.version("X64-v1")
        self.install(MELLOW_UPDATE_PREVIOUS=active, MELLOW_UPDATE_ID="X64-v2")
        self.assertFalse(lock.exists())
        self.version("X64-v2")

    def test_arm64_uses_the_right_archive_in_a_custom_directory(self):
        self.dest = self.home / "other bin"
        self.install(cpu="aarch64", MELLOW_INSTALL_DIR=self.dest)
        self.version("ARM64-v1")
        self.install("--from", self.release, cpu="arm64", MELLOW_INSTALL_DIR=self.dest)
        self.version("ARM64-v1")

    def test_rejects_changes_before_switching_releases(self):
        self.install()
        link = self.current.readlink()
        self.build("v2")
        path = self.release / builder["ARCHIVES"]["X64"]
        path.write_bytes(path.read_bytes() + b"bad")
        self.assertIn(b"checksum", self.install(success=False).stderr)
        self.build("v2", missing="mellow-sync")
        self.install(success=False)
        for tool in ("mellow-rescue", "mellow-relay-update"):
            self.build("v2", broken=tool)
            self.install(success=False)
        self.assertEqual(self.current.readlink(), link)
        self.version("X64-v1")
        self.assertEqual(list(self.current.parent.glob(".install.*")), [])

    def test_preserves_unmanaged_files_links_and_modified_releases(self):
        self.dest.mkdir(parents=True)
        path = self.dest / TOOLS[0]
        path.write_text("other")
        self.install(success=False)
        self.assertEqual(path.read_text(), "other")
        path.unlink()
        path.symlink_to("unknown")
        self.install(success=False)
        self.assertEqual(path.readlink(), Path("unknown"))
        path.unlink()
        self.install()
        path.write_text("changed")
        self.install(success=False)
        self.assertEqual(path.read_text(), "changed")
        self.current.unlink()
        self.current.symlink_to(self.home)
        self.install(success=False)
        self.assertEqual(self.current.readlink(), self.home)

    def test_rejects_mistakes_without_downloading(self):
        self.install("--help")
        self.install("--from", success=False)
        self.install(MELLOW_INSTALL_DIR="relative", success=False)
        self.install(cpu="i686", success=False)
        self.assertFalse(self.dest.exists())
        self.dest.mkdir(parents=True)
        self.dest.chmod(0o777)
        self.install(success=False)
        self.assertEqual(list(self.dest.iterdir()), [])

    def test_release_urls_cannot_inject_commands_or_downgrade(self):
        for url in [
            "http://releases.example",
            "https://user@host",
            "https://host:99999",
            BASE + "?",
            BASE + "/..",
            BASE + "'; exit 0",
            BASE + "\n#",
        ]:
            with self.subTest(url=url), self.assertRaises(ValueError):
                builder["installer"](self.release, url)
