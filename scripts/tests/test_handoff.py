import runpy
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

handoff = runpy.run_path(Path(__file__).resolve().parents[1] / "with-handoff.py")


class TestIsolation(unittest.TestCase):
    def test_matching_original_namespace_always_stops_the_test(self):
        isolate = handoff["isolated"]
        command = Mock()
        original = ["user:a", "net:a"]
        for ids in (original, ["user:a", "net:b"], ["user:b", "net:a"]):
            with (
                patch.dict(isolate.__globals__, checked=command, namespaces=Mock(return_value=ids)),
                self.assertRaisesRegex(RuntimeError, "namespaces"),
            ):
                isolate(original)
        command.assert_not_called()

    def test_rejects_an_extra_interface_even_in_a_new_namespace(self):
        isolate = handoff["isolated"]
        command = Mock(return_value="1: lo: <LOOPBACK>\n2: eth0: <BROADCAST>\n")
        with (
            patch.dict(isolate.__globals__, checked=command, namespaces=lambda: ["u2", "n2"]),
            self.assertRaisesRegex(RuntimeError, "loopback"),
        ):
            isolate(["u1", "n1"])
        command.assert_called_once_with("ip", "-o", "link")

    def test_only_the_expected_connections_are_affected_in_both_directions(self):
        flows = handoff["flows"]
        rows = [f"0 0 127.0.0.1:{port} 127.0.0.1:5000" for port in (1234, 5678)]
        self.assertEqual(
            flows(rows, 5000, 2),
            [(1234, 5000), (5000, 1234), (5678, 5000), (5000, 5678)],
        )
        with self.assertRaises(RuntimeError):
            flows(rows, 5000, 5)
        for invalid in ("192.0.2.1:1234", "127.0.0.1:0", "127.0.0.1:1234;"):
            with self.assertRaises(ValueError):
                flows([rows[0].replace("127.0.0.1:1234", invalid), rows[1]], 5000, 2)
