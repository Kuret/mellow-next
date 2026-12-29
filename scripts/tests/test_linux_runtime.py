import runpy
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

runtime = runpy.run_path(str(Path(__file__).resolve().parents[1] / "linux-runtime.py"))


class LinuxRuntimeTest(unittest.TestCase):
    def test_reads_requirements_only(self):
        info = """
Version definition section '.gnu.version_d'
    0x0010: Rev: 1  Name: GLIBC_2.44
Version needs section '.gnu.version_r'
    0x0020:   Name: GLIBC_2.36  Flags: none  Version: 2
    0x0030:   Name: GLIBCXX_3.4.30  Flags: none  Version: 3
    0x0040:   Name: GLIBC_ABI_DT_RELR  Flags: none  Version: 4
    0x0050:   Name: GCC_12.0.0  Flags: none  Version: 5
    0x0060:   Name: CXXABI_1.3.13  Flags: none  Version: 6
    0x0070:   Name: CXXABI_TM_1  Flags: none  Version: 7
    0x0080:   Name: GLIBC_2.9  Flags: none  Version: 8
    0x0090:   Name: NSS_3.68  Flags: none  Version: 9
"""
        self.assertEqual(runtime["incompatible"](info), [])

    def test_rejects_private_unknown_and_newer_requirements(self):
        bad = [
            "GLIBC_PRIVATE",
            "GLIBC_2.37",
            "GLIBCXX_3.4.31",
            "CXXABI_1.3.14",
            "GCC_13.0.0",
        ]
        info = "Version needs section\n" + "\n".join(
            f"  Name: {name}  Flags: none" for name in bad + bad
        )
        self.assertEqual(runtime["incompatible"](info), sorted(bad))

    def test_checks_nested_libraries_without_running_them(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "credits.txt").write_text("GLIBC_2.44")
            with self.assertRaisesRegex(ValueError, "No ELF"):
                runtime["audit"](root)
            (root / "gecko").mkdir()
            (root / "gecko/libxul.so").write_bytes(b"\x7fELF")
            with patch("subprocess.check_output") as run:
                run.return_value = "Version needs section\n  Name: GLIBC_2.44"
                with self.assertRaisesRegex(
                    ValueError, "gecko/libxul.so requires GLIBC_2.44"
                ):
                    runtime["audit"](root)
                self.assertEqual(run.call_args.args[0][0], "readelf")
