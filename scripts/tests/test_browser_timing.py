import io
import json
import os
import runpy
import socket
import subprocess as sp
import sys
import tempfile
import unittest
from contextlib import contextmanager
from pathlib import Path
from unittest.mock import MagicMock, Mock, patch
from urllib.request import Request, urlopen

scripts = Path(__file__).resolve().parents[1]
with patch.object(sys, "path", [str(scripts), *sys.path]):
    timing = runpy.run_path(str(scripts / "browser-timing.py"))


class TestBrowserTiming(unittest.TestCase):
    def setUp(self):
        self.label = set(range(120))
        self.empty = (self.label, set())
        self.inserted = (set(range(100, 220)), self.label)

    def reveal(self, trace, frames, *, before=None, peer=None, opening=True):
        measure = timing["reveal_action"]
        clock = Mock()
        clock.monotonic_ns.side_effect = [0, 100000000, 1000000000]
        self.toggle = Mock()
        self.focus = Mock()
        blank = (set(), set())
        window = self.inserted if opening else self.empty
        sample = Mock(side_effect=[
            (1000000000, 1000, [peer or window, before or blank]),
            *((1000000000 + delay * 1000, 1200, [window, view]) for delay, view in frames),
        ])
        with patch.dict(measure.__globals__, time=clock):
            result = measure(
                trace, 3, 0, "open" if opening else "close", [self.label, self.label],
                Mock(), {}, sample=sample, hidden=1, focus=self.focus, toggle=self.toggle,
            )
        clock.sleep.assert_called_once_with(0.9)
        return result

    def test_reveal_separates_wait_from_first_nonblank_capture(self):
        for opening, expected in [(True, self.inserted), (False, self.empty)]:
            trace = io.StringIO()
            result = self.reveal(trace, [(7000, (set(), set())), (20000, expected)], opening=opening)
            self.focus.assert_called_once_with(1)
            self.toggle.assert_called_once_with()
            self.assertEqual(json.loads(trace.getvalue()), result)
            self.assertEqual(result["first_capture"], "current")
            self.assertEqual(result["hidden_us"], 1000000)
            self.assertEqual(result["reveal_us"], 20000)
            self.assertEqual(result["receiver"], 2)
            self.assertEqual(result["samples"], 2)

    def test_reveal_fails_on_stale_first_capture_even_if_next_frame_matches(self):
        trace = io.StringIO()
        with self.assertRaises(RuntimeError):
            self.reveal(trace, [(15000, self.empty), (32000, self.inserted)])
        failed = json.loads(trace.getvalue())
        self.assertEqual(failed["first_capture"], "stale")
        self.assertEqual(failed["reveal_us"], 15000)
        self.assertFalse(failed["timeout"])

    def test_only_the_reveal_counts_toward_the_latency_target(self):
        rows = [{"hidden_us": 1040000, "reveal_us": 1012000}]
        waiting = timing["describe"](rows, "hidden_us")
        self.assertEqual(waiting["p50_ms"], 1040)
        self.assertNotIn("second_misses", waiting)
        self.assertNotIn("over_100ms", waiting)
        self.assertEqual(timing["describe"](rows, "reveal_us")["second_misses"], 1)

    def test_reveal_records_timeout_without_fabricating_a_latency(self):
        trace = io.StringIO()
        with self.assertRaises(RuntimeError):
            self.reveal(trace, [(timing["TIMEOUT_US"], (set(), set()))])
        failed = json.loads(trace.getvalue())
        self.assertTrue(failed["timeout"])
        self.assertIsNone(failed["reveal_us"])

    def test_reveal_requires_collapsed_sidebar_before_toggle(self):
        with self.assertRaisesRegex(RuntimeError, "reopened"):
            self.reveal(io.StringIO(), [], before=self.empty)
        self.toggle.assert_not_called()

    def test_reveal_reports_other_windows_still_behind(self):
        trace = io.StringIO()
        with self.assertRaises(RuntimeError):
            self.reveal(trace, [(20000, self.inserted)], peer=self.empty)
        self.assertEqual(json.loads(trace.getvalue())["other_windows_behind"], [1])

    def test_handoff_starts_after_local_input_and_requires_all_stale_peers(self):
        measure = timing["handoff_action"]
        for opening in (True, False):
            with self.subTest(opening=opening):
                trace = io.StringIO()
                clock = Mock()
                clock.monotonic_ns.return_value = 2500000000
                changes = []
                shown, prior = (self.inserted, self.empty) if opening else (self.empty, self.inserted)
                sample = Mock(side_effect=[
                    (2400000000, 1000, [prior, shown]),
                    (2550000000, 1000, [prior, shown]),
                    (3150000000, 1000, [shown, shown]),
                ])
                with patch.dict(measure.__globals__, time=clock):
                    row = measure(
                        trace, 1, 1, "open" if opening else "close", [self.label, self.label],
                        lambda c=changes: c.append("edit"), {}, sample=sample, route=changes.append,
                    )
                self.assertEqual(changes, ["hold", "edit", "change", "restore"])
                self.assertEqual(row["remote_us"], 650000)
                self.assertTrue(row["handoff"])

    def test_handoff_refuses_to_time_an_edit_that_arrived_before_the_change(self):
        measure = timing["handoff_action"]
        with patch.dict(measure.__globals__, time=Mock()), self.assertRaises(RuntimeError):
            measure(
                io.StringIO(), 1, 1, "open", [self.label, self.label], Mock(), {},
                sample=lambda _: (0, 0, [self.inserted, self.inserted]), route=Mock(),
            )

    def test_preserve_first_failed_frame_only_inside_a_failing_trial(self):
        observe = timing["observe_failure"]
        calls = Mock(return_value=b"first")
        with (
            tempfile.TemporaryDirectory() as root,
            patch.dict(observe.__wrapped__.__globals__, checked=calls),
        ):
            frame = Path(root) / "failure.png"
            with observe([], frame):
                pass
            calls.assert_not_called()
            for data in (b"first", b"second"):
                calls.return_value = data
                with self.assertRaises(TimeoutError) as failure, observe([(3, "Gecko")], frame):
                    raise TimeoutError("page")
                self.assertIn("Gecko", failure.exception.__notes__[0])
                self.assertEqual(frame.read_bytes(), b"first")
            calls.assert_called_with("grim", "-t", "png", "-")

    def test_renderer_stats_exclude_unblocked_edits_and_local_input(self):
        rows = [
            {"sender": 1, "presented_us": [60_000, 10_000], "remote_us": 10_000},
            {
                "sender": 1,
                "suspended_helper_peer": 1,
                "presented_us": [65_000, 31_000],
                "remote_us": 31_000,
            },
            {
                "sender": 1,
                "suspended_helper_peer": 2,
                "presented_us": [55_000, 29_000, 43_000],
                "remote_us": 43_000,
            },
            {
                "sender": 2,
                "suspended_helper_peer": 1,
                "presented_us": [39_000, 12_000],
                "remote_us": 39_000,
            },
        ]
        stats = timing["suspended_stats"](rows)
        self.assertEqual(stats["suspended"]["actions"], 3)
        self.assertEqual(stats["suspended"]["worst_ms"], 43)
        self.assertEqual(stats["suspended_receiver"]["actions"], 2)
        self.assertEqual(stats["suspended_receiver"]["worst_ms"], 39)

    def test_stall_requires_one_known_process(self):
        stall = timing["stall_renderer"]
        pause = Mock()
        for children in (set(), {102, 207}):
            with (
                self.subTest(children=children),
                patch.dict(os.environ, MELLOW_CEF_OSR=sys.executable),
                patch.dict(
                    stall.__wrapped__.__globals__,
                    renderer_children=Mock(return_value=children),
                    suspended=pause,
                ),
                self.assertRaises(RuntimeError),
                stall(None, "Chromium", 0),
            ):
                self.fail("A stall started without one shared helper.")
        pause.assert_not_called()

    def test_only_a_direct_child_can_be_paused_and_it_resumes_on_error(self):
        pause = timing["suspended"]
        signals = Mock(SIGSTOP=19, SIGCONT=18)
        files = Mock()
        files.pidfd_open.return_value = 809
        children = {800}
        with patch.dict(
            pause.__wrapped__.__globals__,
            signal=signals,
            os=files,
            renderer_children=lambda *_: children,
        ):
            with self.assertRaises(RuntimeError), pause(None, None, 801):
                self.fail("An unrelated process was accepted.")
            signals.pidfd_send_signal.assert_not_called()
            with self.assertRaises(TimeoutError), pause(None, None, 800):
                raise TimeoutError
        self.assertEqual(
            [c.args for c in signals.pidfd_send_signal.call_args_list],
            [(809, 19), (809, 18)],
        )
        self.assertEqual(files.close.call_count, 2)

    @contextmanager
    def restart(self, *, home="helper", children=(800,), clock=()):
        """Yield a HelperRestart with every process lookup and signal mocked."""
        kind = timing["HelperRestart"]
        found = Mock(return_value=set(children))
        signals = Mock(SIGKILL=9)
        pause = MagicMock()
        pause.return_value.__enter__.return_value = 809
        root = Path("/fixture")
        with (
            patch.dict(
                kind.__init__.__globals__,
                renderer_children=found, page_helper=Mock(), signal=signals,
                suspended=pause, time=Mock(monotonic_ns=Mock(side_effect=clock)),
            ),
            patch.object(
                Path, "resolve", autospec=True,
                side_effect=lambda path, strict=False: root / home if path.name == "cwd" else path,
            ),
        ):
            process = Mock()
            process.poll.return_value = None
            yield lambda: kind(process, "Chromium", root, self.arrived), found, signals, process

    def test_restart_refuses_a_helper_it_cannot_prove_it_owns(self):
        self.arrived = []
        for options in (
            {"children": ()},
            {"children": (800, 801)},
            {"home": "/home/someone"},
            {"home": "/fixture-other/helper"},
            {"home": "/fixture"},
        ):
            with (
                self.subTest(options=options), self.restart(**options) as (make, _, signals, _),
                self.assertRaises(RuntimeError),
            ):
                make()
            signals.pidfd_send_signal.assert_not_called()

    def test_restart_checks_ownership_again_before_the_kill(self):
        self.arrived = []
        for change in ("replaced", "exited"):
            with (
                self.subTest(change=change),
                self.restart(clock=[1]) as (make, found, signals, process),
            ):
                helper = make()
                if change == "replaced":
                    found.return_value = {801}
                else:
                    process.poll.return_value = 0
                with self.assertRaises(RuntimeError):
                    helper.crash()
                signals.pidfd_send_signal.assert_not_called()
        with self.restart(clock=[1]) as (make, _, signals, _):
            helper = make()
            helper.crash()
            with self.assertRaises(RuntimeError):
                helper.crash()
            signals.pidfd_send_signal.assert_called_once_with(809, 9)

    def test_restart_reports_only_intervals_it_observed(self):
        self.arrived = [1]
        # Kill, two exit checks, reload, then two start checks.
        clock = [n * 1000 for n in (110, 115, 140, 480, 490, 530)]
        with self.restart(clock=clock) as (make, found, _, _):
            helper = make()
            helper.crash()
            self.assertIsNone(helper.check())
            self.assertEqual(
                helper.report(100_000, 130_000),
                {"helper": "exit", "killed_us": 10, "gone_us": None, "overlap_us": 20},
            )
            found.return_value = set()
            self.assertEqual(helper.check(), 140_000)
            self.assertEqual(helper.report(100_000, 200_000)["overlap_us"], 30)
            reload = Mock()
            helper.relaunch(reload)
            reload.assert_called_once_with()
            helper.check()
            # A reload alone does not prove that a process was starting.
            self.assertEqual(
                helper.report(500_000, 520_000),
                {
                    "helper": "start", "reload_us": -20, "seen_us": None,
                    "requested_us": None, "overlap_us": 0,
                },
            )
            found.return_value = {900}
            helper.check()
            self.assertEqual(helper.report(500_000, 600_000)["overlap_us"], 70)
            self.arrived.append(570_000)
            started = helper.report(500_000, 600_000)
            self.assertEqual((started["requested_us"], started["overlap_us"]), (70, 40))
            # The page had already been requested when this edit began.
            self.assertEqual(helper.report(580_000, 600_000)["overlap_us"], 0)
            # A request after the last capture belongs outside the edit.
            early = helper.report(500_000, 560_000)
            self.assertEqual((early["requested_us"], early["overlap_us"]), (None, 30))

    def test_restart_rejects_an_unexpected_process_change(self):
        self.arrived = []
        with self.restart(clock=range(9)) as (make, found, _, _):
            helper = make()
            found.return_value = set()
            with self.assertRaisesRegex(RuntimeError, "before the kill"):
                helper.check()
            with self.assertRaisesRegex(RuntimeError, "still running"):
                helper.relaunch(Mock())
            found.return_value = {800, 900}
            with self.assertRaisesRegex(RuntimeError, "before the reload"):
                helper.check()

    def test_edit_trace_includes_helper_checks_made_before_each_capture(self):
        order = []
        helper = Mock()
        helper.check.side_effect = lambda: order.append("check")
        helper.report.return_value = {"helper": "start", "overlap_us": 5}
        frames = [(20_000, 1, [True, False]), (40_000, 1, [True, True])]

        def read():
            order.append("capture")
            return frames.pop(0)

        trace = io.StringIO()
        with patch("time.monotonic_ns", return_value=1000):
            row = timing["measure_visible"](
                trace, 1, 0, "close", 2, lambda: order.append("send"), {}, read, helper=helper
            )
        self.assertEqual(order, ["send", "check", "capture", "check", "capture"])
        helper.report.assert_called_once_with(1000, 40_000)
        self.assertEqual(row["overlap_us"], 5)
        self.assertEqual(json.loads(trace.getvalue()), row)

    def test_restart_stats_leave_out_edits_without_overlap(self):
        def row(helper, overlap, remote):
            return {
                "helper": helper, "overlap_us": overlap, "remote_us": remote,
                "restarted_helper_peer": 2, "presented_us": [remote, 30_000],
            }

        rows = [{"remote_us": 1}, row("exit", 9000, 50_000), row("start", 7000, 60_000)]
        stats = timing["restart_stats"]([*rows, row("start", 0, 900_000)])
        self.assertEqual(stats["with_kill"]["slowest_peer"]["worst_ms"], 50)
        start = stats["during_start"]
        self.assertEqual(start["slowest_peer"]["worst_ms"], 60)
        self.assertEqual(start["restarted_window"]["worst_ms"], 30)
        self.assertEqual((start["shortest_overlap_ms"], start["without_overlap"]), (7, 1))
        with self.assertRaisesRegex(RuntimeError, "helper during start"):
            timing["restart_stats"]([*rows[:2], row("start", 0, 60_000)])

    def test_stopped_split_has_no_article_left(self):
        blue, card = bytes.fromhex("4476ab"), b"\xf8\xf8\xf4"
        self.assertTrue(timing["split_stopped"]([card] * 4))
        self.assertFalse(timing["split_stopped"]([card, card, blue, blue]))

    def recovery(self, clock=(), shots=()):
        """Yield a Recovery whose clock and page captures are mocked."""
        kind = timing["Recovery"]
        times = Mock(monotonic_ns=Mock(side_effect=clock), monotonic=Mock(return_value=0))
        ppm = [b"P6\n401 500\n255\n" + rgb for rgb in shots]
        return (
            kind("/trail-2", 1, 0, "Gecko", 2),
            patch.dict(kind.__init__.__globals__, time=times, checked=Mock(side_effect=ppm)),
        )

    @staticmethod
    def page(upper, lower=None, panel=None):
        """One 401 by 500 page capture. A panel is ink of the given width."""
        lines = [bytes(c) * 401 for c in [upper] * 250 + [lower or upper] * 250]
        if panel:
            for y in range(100, 110):
                row = bytearray(lines[y])
                row[300 : 300 + panel * 3] = bytes(panel * 3)
                lines[y] = bytes(row)
        return b"".join(lines)

    @staticmethod
    def shared(page, actor=1):
        """The edit capture that contains the same page, for two windows."""
        left = (actor * 940 + 392) * 3
        width = 2 * 940 * 3
        rows = [page[y * 1203 : (y + 1) * 1203] for y in range(78, 173)]
        return b"".join(bytes(left) + r + bytes(width - left - 1203) for r in rows), width

    def test_recovery_colors_are_distinct_from_each_other_and_the_article(self):
        color = timing["recovery_color"]
        colors = [color(i) for i in range(2048)]
        self.assertEqual(len(set(colors)), 2048)
        # Every step is 8, so two tolerances of 2 cannot overlap.
        self.assertFalse(any(channel % 8 for c in colors for channel in c))
        self.assertTrue(all(abs(c[2] - 0xAB) > 4 for c in colors))
        with self.assertRaises(ValueError):
            color(2048)

    def test_only_the_exact_recovery_url_gets_its_color(self):
        recovery, _ = self.recovery()
        served = {}
        arrived = []
        agent = {"User-Agent": "Firefox/1"}
        with timing["site"](mixed=True, arrived=arrived, recoveries=served) as (base, loads):
            def get(path):
                return urlopen(Request(base + path, headers=agent)).read()

            self.assertIn(b"#4476ab", get("/trail-2"))
            served["/trail-2"] = recovery
            self.assertIn(b"#4476ab", get("/trail-1"))
            self.assertIn(b"#4476ab", get("/trail-02"))
            self.assertEqual(recovery.requests, [])
            self.assertIn(recovery.color.hex().encode(), get("/trail-2"))
        self.assertEqual(recovery.requests, [(arrived[-1], "Gecko")])
        self.assertEqual(loads, [(n, "Gecko") for n in (2, 1, 2, 2)])

    def test_recovery_reports_one_clock_and_bounds_each_paint(self):
        blue = bytes.fromhex("4476ab")
        card = b"\xf8\xf8\xf4"
        panel = self.page(card, panel=110)
        color = timing["recovery_color"](0)
        # Look before the reload, reload, send, then one look afterwards.
        clock = [n * 1000 for n in (300, 310, 400, 408, 700, 712)]
        recovery, mocks = self.recovery(clock, [panel, self.page(color)])
        served = {}
        with mocks:
            for begin, end, page in (
                (110, 120, self.page(blue)),
                (120, 130, self.page(card)),  # An empty pane is not the panel.
                (130, 145, panel),
                (145, 155, panel),
            ):
                recovery.edit_frame(begin * 1000, end * 1000, *self.shared(page))
            recovery.settle()
            shortcut = Mock()
            recovery.reload(served, shortcut)
            shortcut.assert_called_once_with()
            self.assertIs(served["/trail-2"], recovery)
            recovery.edit_frame(420_000, 430_000, *self.shared(panel))
            recovery.serve(450_000, "Gecko")
            recovery.edit_frame(460_000, 470_000, *self.shared(self.page(blue)))
            recovery.edit_frame(480_000, 495_000, *self.shared(self.page(color, card)))
            recovery.finish()
            row = recovery.report(100_000)
        self.assertEqual(row, {
            "kind": "recovery", "engine": "Gecko", "path": "/trail-2",
            "restarted_helper_peer": 2, "shortcut_us": 8, "requested_us": 50,
            "paint_last_missed_us": 60, "paint_seen_by_us": 95, "paint_capture_us": 15,
            "panel_last_missed_us": 20, "panel_seen_by_us": 45,
        })

    def test_recovery_does_not_call_an_empty_pane_a_crash_panel(self):
        card = b"\xf8\xf8\xf4"
        for width in (None, 30):
            page = self.page(card, panel=width)
            recovery, mocks = self.recovery([1000, 2000], [page])
            with self.subTest(width=width), mocks:
                recovery.settle()
                self.assertEqual(recovery.panel(), (None, None))

    def test_recovery_refuses_an_old_color_and_unproven_requests(self):
        color = timing["recovery_color"](0)
        card = b"\xf8\xf8\xf4"
        # The new color must not be on screen before the reload.
        recovery, mocks = self.recovery([1, 2], [self.page(color)])
        with mocks:
            with self.assertRaisesRegex(RuntimeError, "changed before"):
                recovery.settle()
            with self.assertRaisesRegex(RuntimeError, "not captured"):
                recovery.reload({}, Mock())
        for requests, message in (
            ([], "request"),
            ([(9000, "Chromium")], "request"),
            ([(9000, "Gecko")] * 2, "request"),
            ([(7000, "Gecko")], "order"),  # Before the shortcut.
            ([(21_000, "Gecko")], "order"),  # After the paint.
        ):
            recovery, mocks = self.recovery([1, 2, 8000, 8500], [self.page(card, panel=110)])
            with self.subTest(requests=requests), mocks:
                recovery.settle()
                recovery.reload({}, Mock())
                recovery.edit_frame(10_000, 20_000, *self.shared(self.page(color)))
                recovery.requests = requests
                with self.assertRaisesRegex(RuntimeError, message):
                    recovery.report(0)

    def test_page_watch_reuses_the_edit_capture_after_its_end_time(self):
        capture = timing["capture"]
        ppm = b"P6\n1880 95\n255\n" + bytes(1880 * 95 * 3)
        clock = Mock()
        clock.monotonic_ns.side_effect = [1000, 9000] * 2
        checked = Mock(return_value=ppm)
        watch = Mock()
        with patch.dict(capture.__globals__, time=clock, checked=checked):
            plain = capture(2, first=2, rows=3, columns=188)
            self.assertEqual(plain, capture(2, first=2, rows=3, columns=188, watch=watch))
        self.assertEqual(checked.call_count, 2)
        self.assertEqual(checked.call_args_list[0], checked.call_args_list[1])
        self.assertEqual(clock.monotonic_ns.call_count, 4)
        watch.assert_called_once()
        begin, end, rgb, stride = watch.call_args.args
        self.assertEqual((begin, end, len(rgb), stride), (1000, 9000, 1880 * 95 * 3, 5640))

    def test_mixed_rounds_record_each_recovery_beside_unchanged_edits(self):
        trials = timing["mixed_trials"]
        card = self.page(b"\xf8\xf8\xf4", panel=110)
        loads, served, edits = [], {}, []
        state = {"page": card, "opened": 0}

        def load():
            number = 2 * (len(served) - 1) + 2 if state["reload"] else state["opened"]
            loads.append((number, "Gecko"))
            if state["reload"]:
                recovery = served[f"/trail-{number}"]
                recovery.serve(timing["time"].monotonic_ns(), "Gecko")
                state["page"] = self.page(recovery.color)

        def checked(*command):
            if command[0] == "grim":
                return b"P6\n401 500\n255\n" + state["page"]
            if command == ("wtype", "-M", "ctrl", "-k", "r", "-m", "ctrl"):
                state["reload"] = True
                load()
            return b""

        def measure(trace, number, source, kind, count, send, metadata, read, **options):
            if kind == "open":
                state.update(page=card, reload=False, opened=state["opened"] + 1)
                load()
            send()
            read()
            edits.append((kind, options["helper"] is not None))
            return {"kind": kind}

        def capture(count, first, rows, columns, watch=None):
            if watch is not None:
                now = timing["time"].monotonic_ns()
                watch(now, now, *self.shared(state["page"], watch.__self__.actor))
            return 0, 0, [None] * count

        def restart(author):
            helper = Mock(killed=timing["time"].monotonic_ns())
            helper.relaunch.side_effect = lambda reload: reload()
            return helper

        trace = io.StringIO()
        clock = Mock(wraps=timing["time"], sleep=Mock())
        with patch.dict(
            trials.__globals__, checked=checked, measure_visible=measure, capture=capture,
            mixed_state=Mock(return_value=True), split_frame=Mock(return_value=1),
            control=Mock(), time=clock,
        ):
            results = trials(
                trace, 3, [None] * 2, Mock(), Mock(return_value=True), None,
                ("http://test", loads), {"engine": "Gecko"},
                restart=restart, recoveries=served,
            )
        self.assertEqual(len(results), 30)
        self.assertEqual([k for k, helper in edits if helper], ["split", "close"] * 3)
        rows = [json.loads(line) for line in trace.getvalue().splitlines()]
        self.assertEqual([r["path"] for r in rows], ["/trail-2", "/trail-4", "/trail-6"])
        self.assertEqual([r["restarted_helper_peer"] for r in rows], [1, 2, 1])
        self.assertTrue(all(r["panel_seen_by_us"] is not None for r in rows))
        self.assertEqual(rows, [r.row for r in served.values()])

    def test_recovery_stats_keep_unidentified_panels_out_of_the_timing(self):
        def row(requested, missed, painted, panel):
            return {
                "requested_us": requested, "paint_last_missed_us": missed,
                "paint_seen_by_us": painted, "panel_last_missed_us": None,
                "panel_seen_by_us": panel,
            }

        rows = [row(300_000, 310_000, 330_000, 45_000), row(200_000, None, 250_000, None)]
        stats = timing["recovery_stats"](rows)
        self.assertEqual(stats["reload_to_request"]["worst_ms"], 300)
        self.assertEqual(stats["reload_to_paint_upper_bound"]["worst_ms"], 330)
        self.assertEqual(stats["widest_paint_uncertainty_ms"], 50)
        self.assertEqual(stats["kill_to_crash_panel_upper_bound"]["actions"], 1)
        self.assertEqual(stats["crash_panel_unidentified"], 1)
        self.assertNotIn(
            "kill_to_crash_panel_upper_bound", timing["recovery_stats"](rows[1:])
        )

    def test_packet_loss_is_distinct_from_relay_delay(self):
        parameters = timing["link_parameters"]
        with patch.dict(os.environ, {}, clear=True):
            self.assertEqual(parameters(150), {"rtt_ms": 150})
            os.environ["MELLOW_TEST_NETEM"] = "1"
            self.assertEqual(parameters(None), {"rtt_ms": None, "netem": True})
            self.assertEqual(parameters(150), {"rtt_ms": 150, "netem": True})

    def test_shared_rate_has_no_random_packet_loss(self):
        with patch.dict(os.environ, {"MELLOW_TEST_NETEM": "shared"}, clear=True):
            self.assertEqual(
                timing["link_parameters"](None),
                {"rtt_ms": None, "shared_mbit_s": 10, "delay_ms": 45},
            )

    def test_only_a_complete_row_can_count(self):
        visible = timing["visible"]
        for transition in [
            (set(), self.label),
            (self.label, self.label),
            (set(), set()),
            (set(range(170, 240)), set()),
        ]:
            for opening in (True, False):
                self.assertFalse(visible(self.label, transition, opening))
        self.assertTrue(visible(self.label, self.empty, False))
        self.assertTrue(visible(self.label, self.inserted, True))
        self.assertFalse(visible(self.label, self.empty, True))
        self.assertFalse(visible(self.label, self.inserted, False))

    def test_all_clients_must_show_the_same_transition(self):
        measure = timing["measure_action"]
        trace = io.StringIO()
        frames = [
            (21000, 3, [self.inserted, self.empty, self.empty]),
            (45000, 4, [self.empty, self.inserted, self.empty]),
            (70000, 5, [self.empty, self.inserted, self.inserted]),
            (94000, 7, [self.inserted] * 3),
        ]
        sent = []
        with (
            patch.dict(measure.__globals__, capture=lambda _: frames.pop(0)),
            patch("time.monotonic_ns", return_value=1000),
        ):
            row = measure(
                trace, 1, 0, "open", [self.label] * 3, lambda: sent.append(True), {}
            )
        self.assertEqual(sent, [True])
        self.assertEqual(row["presented_us"], [93, 44, 69])
        self.assertEqual(row["sender_us"], 93)
        self.assertEqual(row["remote_us"], 69)
        self.assertEqual(row["elapsed_us"], 93)
        self.assertEqual(row["samples"], 4)
        self.assertEqual(json.loads(trace.getvalue()), row)

    def test_mixed_edits_require_the_correct_row_order_and_depth(self):
        def strokes(start, end):
            return {
                y * timing["MASK_STRIDE"] + x
                for x in range(start, end)
                for y in range(6, 12)
            }

        new = strokes(22, 32) | strokes(45, 93)
        globe = strokes(24, 28)
        title = globe | strokes(44, 84)
        summit = globe | strokes(45, 116)
        bay = globe | strokes(45, 66)
        nested = [{pixel + 28 for pixel in row} for row in (summit, bay)]
        badge = strokes(175, 186)

        def shows(expected, *rows):
            return timing["mixed_state"](new, rows, expected)

        self.assertTrue(shows(["open"], title, new, set()))
        self.assertFalse(shows(["Summit trail"], title, new, set()))
        self.assertTrue(shows(["Summit trail"], summit, new, set()))
        self.assertFalse(shows(["Summit trail"], summit, new, title))
        self.assertFalse(shows(["Summit trail", "Bay"], summit, bay, set()))
        self.assertTrue(shows(["Summit trail", "Bay"], summit, bay, new))
        self.assertFalse(shows(["nested Summit trail", "nested Bay"], summit, bay, new))
        self.assertTrue(shows(["nested Summit trail", "nested Bay"], *nested, new))
        self.assertFalse(shows(["nested Bay", "nested Summit trail"], *nested, new))
        split = ["split Summit trail", "split Bay"]
        self.assertFalse(shows(split, *nested, new))
        self.assertFalse(shows(split, nested[0] | badge, nested[1], new))
        self.assertTrue(shows(split, nested[0] | badge, nested[1] | badge, new))
        self.assertFalse(shows(["nested Bay"], nested[1] | badge, new, set()))
        self.assertTrue(shows(["nested Bay"], nested[1], new, set()))
        self.assertTrue(shows([], new, set(), set()))

    def test_preview_requires_the_lower_half_of_a_painted_article(self):
        ready = timing["split_ready"]
        plain = bytes.fromhex("4476ab")
        tint = bytes.fromhex("456fa6")
        self.assertTrue(ready((plain,) * 4, False))
        self.assertTrue(ready((plain, plain, tint, tint), True))
        self.assertFalse(ready((tint, tint, plain, plain), True))
        self.assertFalse(ready((plain, plain, tint, plain), True))
        self.assertFalse(ready((plain, plain, tint, tint), False))
        self.assertFalse(ready((plain,) * 4, True))
        self.assertFalse(ready((tint,) * 4, False))

    def test_folder_setup_requires_both_roots_before_the_empty_insert_position(self):
        ready = timing["seeded_view"]
        root = self.inserted[0]
        self.assertTrue(ready(self.label, (root, root, *self.empty)))
        self.assertFalse(ready(self.label, (root, root, *self.inserted)))
        self.assertFalse(ready(self.label, (root, *self.empty, set())))
        self.assertFalse(ready(self.label, (set(), root, *self.empty)))
        self.assertFalse(ready(self.label, (root, root, self.label, root)))

    def test_only_the_offline_receiver_can_lag_before_resume(self):
        prepared = timing["prepared"]
        templates = [self.label] * 2
        before = [self.inserted, self.empty]
        self.assertTrue(prepared(templates, before, 1, True))
        self.assertTrue(prepared(templates, before, 0, False))
        self.assertFalse(prepared(templates, before, 1, False))
        self.assertFalse(prepared(templates, [self.inserted] * 2, 1, True))
        self.assertFalse(prepared(templates, [self.empty] * 2, 1, True))
        self.assertFalse(prepared(templates, [self.inserted, (set(), set())], 1, True))

    def test_each_receiver_catches_up_on_both_opens_and_closes(self):
        for count in (2, 5):
            seen = set()
            for i in range(2 * count):
                seen.add((timing["resume_receiver"](i, count), i % 2))
            self.assertEqual(seen, {(n, k) for n in range(count) for k in (0, 1)})

    def wake(self, frames, *, opening=True, peer=None):
        self.trace = io.StringIO()
        views = {"blank": (set(), set()), "torn": (self.label, self.label)}
        views["old"], views["new"] = (
            (self.empty, self.inserted) if opening else (self.inserted, self.empty)
        )
        shots = [(at * 1000, 5, [views[peer or "new"], views[name]]) for at, name in frames]
        return timing["wake_action"](
            self.trace, 1, 1, "open" if opening else "close", [self.label] * 2,
            Mock(), {"missed": 200}, sample=lambda _: shots.pop(0), start=0,
        )

    def test_wake_times_local_state_and_catch_up_separately(self):
        for opening in (True, False):
            row = self.wake(
                [(9, "blank"), (40, "old"), (60, "old"), (390, "new"), (100390, "new")], opening=opening
            )
            self.assertEqual(row["first_visible"], "local")
            self.assertEqual((row["first_visible_us"], row["caught_up_us"]), (40, 390))
            self.assertEqual(json.loads(self.trace.getvalue()), row)

    def test_wake_does_not_claim_a_local_frame_it_never_captured(self):
        row = self.wake([(9, "blank"), (45, "new"), (100045, "new")])
        self.assertEqual(row["first_visible"], "caught_up")
        self.assertEqual(row["first_visible_us"], row["caught_up_us"])

    def test_wake_requires_a_fresh_stable_window_after_regression(self):
        for opening in (True, False):
            row = self.wake([(40, "new"), (80, "old"), (100, "new"),
                             (100099, "new"), (100100, "new")], opening=opening)
            self.assertEqual((row["first_visible"], row["first_visible_us"]), ("caught_up", 40))
            self.assertEqual(row["caught_up_us"], 100)
            self.assertEqual(row["samples"], 5)

    def test_wake_transient_current_does_not_succeed_at_timeout(self):
        late = timing["TIMEOUT_US"]
        with self.assertRaises(RuntimeError):
            self.wake([(40, "new"), (80, "old"), (late, "old")])
        row = json.loads(self.trace.getvalue())
        self.assertEqual((row["first_visible"], row["first_visible_us"]), ("caught_up", 40))
        self.assertIsNone(row["caught_up_us"])
        self.assertTrue(row["timeout"])

    def test_wake_first_counts_distinguish_old_from_caught_up(self):
        rows = [{"first_visible": "local"}, {"first_visible": "caught_up"},
                {"first_visible": "caught_up"}]
        self.assertEqual(timing["wake_first_counts"](rows),
                         {"first_visible_local": 1, "first_visible_caught_up": 2})

    def test_wake_rejects_unreadable_vanishing_or_missing_edits(self):
        late = timing["TIMEOUT_US"]
        for frames, state, timeout in [
            ([(40, "torn")], "unreadable", False),
            ([(40, "old"), (60, "torn")], "local", False),
            ([(40, "old"), (60, "blank")], "local", False),
            ([(40, "old"), (late, "old")], "local", True),
            ([(late, "blank")], None, True),
        ]:
            with self.subTest(frames=frames):
                with self.assertRaises(RuntimeError):
                    self.wake(frames)
                row = json.loads(self.trace.getvalue())
                self.assertEqual((row["first_visible"], row["timeout"]), (state, timeout))
                self.assertIsNone(row["caught_up_us"])
        with self.assertRaises(RuntimeError):
            self.wake([(40, "new"), (100040, "new")], peer="old")

    def test_exited_sibling_does_not_hide_the_process_being_suspended(self):
        children = Mock()
        children.read_text.return_value = "7 9 10"
        binary = Path("/test/mellow-desktop")
        with (
            patch.object(Path, "glob", return_value=[children]),
            patch.object(Path, "resolve", side_effect=[FileNotFoundError(), binary, Path("/test/other")]),
        ):
            self.assertEqual(timing["renderer_children"](Mock(pid=5), binary), {9})

    def test_wake_observes_a_real_stopped_process_and_its_connection(self):
        live, stopped = timing["live_connections"], timing["process_stopped"]
        code = (
            "import socket,sys; s=socket.create_connection(('127.0.0.1',int(sys.argv[1])));"
            "print('up',flush=True); sys.stdin.readline(); s.close();"
            "print('down',flush=True); sys.stdin.readline()"
        )
        with socket.create_server(("127.0.0.1", 0)) as server:
            child = sp.Popen(
                [sys.executable, "-c", code, str(server.getsockname()[1])],
                stdin=sp.PIPE, stdout=sp.PIPE, text=True,
            )
            with child:
                try:
                    self.assertEqual(child.stdout.readline(), "up\n")
                    self.assertEqual(live(child.pid), 1)
                    child.stdin.write("\n")
                    child.stdin.flush()
                    self.assertEqual(child.stdout.readline(), "down\n")
                    self.assertEqual(live(child.pid), 0)
                    parent = Mock(pid=os.getpid())
                    binary = Path(f"/proc/{child.pid}/exe").resolve(strict=True)
                    with timing["suspended"](parent, binary, child.pid):
                        timing["wait_for"](lambda: stopped(child.pid))
                    timing["wait_for"](lambda: not stopped(child.pid))
                    self.assertIsNone(child.poll())
                finally:
                    child.kill()

    def test_wake_refuses_edits_the_kernel_could_receive(self):
        trials = timing["wake_trials"]
        author = Mock()
        process = Mock(pid=os.getpid())
        # Connected, offline after the command, then connected once stopped.
        live = Mock(side_effect=[1, 0, 1])
        with (
            patch.dict(
                trials.__globals__, relay_signal=Mock(), live_connections=live,
                process_stopped=Mock(return_value=True), suspended=MagicMock(),
            ),
            self.assertRaisesRegex(RuntimeError, "reconnected before"),
        ):
            trials(
                None, author, Mock(), [process] * 2, [self.label] * 2, 1, io.StringIO(), {},
                finder=Mock(), enter=Mock(), toggle=Mock(), wake=Mock(),
                sample=lambda _: (0, 0, [(set(), set())] * 2),
            )
        author.stdin.write.assert_not_called()

    def test_upload_includes_every_window_even_when_the_first_receives_early(self):
        upload = timing["upload_trials"]
        author = Mock()
        signal = Mock(return_value=[
            b'Upload 10202 {"live_us":3, "accept_us":2, "confirmed_us":48}',
            b'Upload 10402 {"live_us":2, "accept_us":1, "confirmed_us":36}',
        ])
        shots = [
            (0, 3, [self.empty, self.empty]),
            (10000, 3, [self.inserted, self.empty]),
            (52000, 3, [self.inserted, self.inserted]),
            (0, 3, [self.inserted, self.inserted]),
            (35000, 3, [self.empty, self.empty]),
        ]
        with (
            patch.dict(upload.__globals__, relay_signal=signal),
            patch("time.monotonic_ns", return_value=0),
        ):
            rows = upload(
                None,
                author,
                [self.label] * 2,
                2,
                io.StringIO(),
                {"folder_tabs": 10_000},
                lambda _: shots.pop(0),
            )
        self.assertEqual([r["through"] for r in rows], [10202, 10402])
        self.assertEqual([r["upload_us"] for r in rows], [52, 35])
        self.assertEqual([r["live_us"] for r in rows], [3, 2])
        self.assertEqual([r["accept_us"] for r in rows], [2, 1])
        self.assertEqual([r["confirmed_us"] for r in rows], [48, 36])
        self.assertEqual(rows[0]["presented_us"], [10, 52])
        self.assertNotIn("sender", rows[0])
        self.assertEqual(
            [c.args[2] for c in signal.call_args_list],
            [b"Ready", b"Queued 10202", b"Applied 10202", b"Queued 10402", b"Applied 10402"],
        )
        self.assertEqual(
            [c.args[0] for c in author.stdin.write.call_args_list],
            [b"queue\n", b"reconnect\n"] * 2,
        )

    def test_upload_does_not_time_an_edit_that_is_already_visible(self):
        upload = timing["upload_trials"]
        with (
            patch.dict(upload.__globals__, relay_signal=Mock()),
            self.assertRaises(RuntimeError),
        ):
            upload(
                None, Mock(), [self.label] * 2, 1, io.StringIO(), {},
                lambda _: (0, 0, [self.empty, self.inserted]),
            )

    def test_resume_clock_follows_the_returning_window(self):
        measure = timing["measure_action"]
        frames = [
            (10000, 3, [self.empty, self.inserted]),
            (52000, 5, [self.empty, self.empty]),
        ]
        with (
            patch.dict(measure.__globals__, capture=lambda _: frames.pop(0)),
            patch("time.monotonic_ns", return_value=0),
        ):
            row = measure(
                io.StringIO(),
                2,
                1,
                "close",
                [self.label] * 2,
                lambda: None,
                {"missed": 200},
            )
        self.assertEqual(row["receiver"], 2)
        self.assertEqual(row["resume_us"], 52)
        self.assertNotIn("remote_us", row)

    def test_incomplete_edits_survive_in_the_trace(self):
        measure = timing["measure_action"]
        trace = io.StringIO()
        end = timing["TIMEOUT_US"] * 1000
        with (
            patch.dict(
                measure.__globals__,
                capture=lambda _: (end, 0, [self.inserted, self.empty]),
            ),
            patch("time.monotonic_ns", return_value=0),
            self.assertRaises(TimeoutError),
        ):
            measure(trace, 2, 1, "close", [self.label] * 2, lambda: None, {})
        row = json.loads(trace.getvalue())
        self.assertTrue(row["timeout"])
        self.assertIsNone(row["remote_us"])
        self.assertEqual(row["presented_us"], [None, end // 1000])

    def test_traffic_counters_exclude_startup_and_include_reconnections(self):
        observe = timing["observe_traffic"]
        samples = iter([(450, 900, 6), (1000, 2000, 11), (1750, 6500, 14)])
        stats = {}
        with (
            patch.dict(
                observe.__wrapped__.__globals__,
                traffic_counters=lambda *_: next(samples),
            ),
            patch("time.sleep"),
            observe(None, Path(), stats, 5, 150, author=True),
        ):
            self.assertEqual(stats, {})
        self.assertEqual(
            stats,
            {
                "to_relay": 750,
                "from_relay": 4500,
                "initial_connections": 11,
                "new_connections": 3,
            },
        )

    def test_each_paired_window_connects_its_history_before_measurement(self):
        observe = timing["observe_traffic"]
        for browsers in (2, 5):
            sockets = browsers * 2
            samples = iter([(10, 15, browsers), (20, 35, sockets), (28, 54, sockets)])
            stats = {}
            with (
                patch.dict(
                    observe.__wrapped__.__globals__,
                    traffic_counters=lambda *_, points=samples: next(points),
                ),
                patch("time.sleep"),
                observe(None, Path(), stats, browsers, None),
            ):
                pass
            self.assertEqual(stats["initial_connections"], sockets)
            self.assertEqual(stats["new_connections"], 0)
            self.assertEqual(stats["to_relay"], 8)
            self.assertEqual(stats["from_relay"], 19)

    def test_reject_incomplete_traffic_samples(self):
        observe = timing["observe_traffic"]
        for initial, final in [
            ((60, 120, 5), (80, 145, 5)),
            ((60, 120, 4), (60, 145, 4)),
            ((60, 120, 4), (80, 0, 4)),
            ((60, 120, 4), (80, 145, 3)),
        ]:
            samples = iter([initial, final])
            with (
                patch.dict(
                    observe.__wrapped__.__globals__,
                    traffic_counters=lambda *_, points=samples: next(points),
                ),
                patch("time.sleep"),
                self.assertRaises(RuntimeError),
                observe(None, Path(), {}, 2, None),
            ):
                pass

    def test_count_every_miss_including_exactly_one_second(self):
        rows = [{"elapsed_us": value} for value in [100000] * 98 + [1010000, 1000000]]
        summary = timing["describe"](rows)
        self.assertEqual(summary["p95_ms"], 100)
        self.assertEqual(summary["p99_ms"], 1000)
        self.assertEqual(summary["over_100ms"], 2)
        self.assertEqual(summary["second_misses"], 2)
