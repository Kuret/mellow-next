"""Check the handoff's journal comparison on disposable SQLite stores."""

import sqlite3
import sys
import tempfile
import unittest
from contextlib import closing
from pathlib import Path
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1]
with patch.object(sys, "path", [str(SCRIPTS), *sys.path]):
    import handoff_test

SWIFT = 5
ONLINE = [4, 4, 4, 4, 4, 2, 3, 1]
OFFLINE = [*ONLINE, 4, 4, 2, 3, 1, SWIFT]
FALLBACK = [*OFFLINE, 4, 4, 4]


def once(test, seconds=10):
    if not test():
        raise TimeoutError


class JournalAgreement(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        # The stores are static, so one reading decides without the 15 s wait.
        waiting = patch.object(handoff_test, "wait_for", once)
        waiting.start()
        self.addCleanup(waiting.stop)

    def write(self, authors):
        """Give all five clients the same journal, each marking its own edits."""
        for client in range(1, 6):
            folder = self.folder(client)
            folder.mkdir(parents=True, exist_ok=True)
            (folder / "test.sqlite").unlink(missing_ok=True)
            with closing(sqlite3.connect(folder / "test.sqlite")) as db, db:
                db.execute(
                    "CREATE TABLE journal"
                    " (op TEXT PRIMARY KEY, seq INTEGER UNIQUE, local_counter INTEGER UNIQUE,"
                    " receipt INTEGER, CHECK (seq IS NOT NULL OR local_counter IS NOT NULL))"
                )
                # As in the app, each device numbers its own edits from one.
                db.executemany(
                    "INSERT INTO journal VALUES (?, ?, ?, NULL)",
                    [
                        (f"op-{seq}", seq, authors[:seq].count(client) if author == client else None)
                        for seq, author in enumerate(authors, 1)
                    ],
                )

    def folder(self, client):
        return self.root / ("wine/drive_c/Profile1" if client == 1 else f"store-{client}")

    def change(self, client, *statements):
        with closing(sqlite3.connect(self.folder(client) / "test.sqlite")) as db, db:
            for statement in statements:
                self.assertEqual(db.execute(statement).rowcount, 1, statement)

    def swap(self, client, a, b):
        self.change(
            client,
            f"UPDATE journal SET seq = 99 WHERE seq = {a}",
            f"UPDATE journal SET seq = {a} WHERE seq = {b}",
            f"UPDATE journal SET seq = {b} WHERE seq = 99",
        )

    def rejects(self, reason, count, **options):
        with self.assertRaisesRegex(AssertionError, reason):
            handoff_test.agree(self.root, count, **options)

    def record_visits(self):
        self.write(ONLINE)
        for client in range(1, 6):
            with closing(sqlite3.connect(self.folder(client) / "test.sqlite")) as db, db:
                db.execute("CREATE TABLE visits(id TEXT PRIMARY KEY, pending INTEGER, sealed TEXT)")
                # Different ciphertext and insertion order, same three visits.
                ids = ["a", "b", "c"] if client % 2 else ["c", "a", "b"]
                db.executemany(
                    "INSERT INTO visits VALUES (?, 0, ?)",
                    [(visit, f"ciphertext-{client}-{visit}") for visit in ids],
                )

    def test_visit_ids_match_across_encrypted_stores(self):
        self.record_visits()
        handoff_test.agree_visits(self.root, 3)
        with self.assertRaisesRegex(AssertionError, "Visit counts"):
            handoff_test.agree_visits(self.root, 4)
        self.change(SWIFT, "UPDATE visits SET id = 'x' WHERE id = 'a'")
        with self.assertRaisesRegex(AssertionError, "distinct histories"):
            handoff_test.agree_visits(self.root, 3)

    def test_offline_history_is_unchanged_until_reconnect(self):
        self.record_visits()
        before = handoff_test.agree_visits(self.root, 3)
        clear = [f"DELETE FROM visits WHERE id = '{key}'" for key in ("a", "b", "c")]
        for client in range(1, SWIFT):
            self.change(client, *clear)
        self.assertEqual(handoff_test.agree_visits(self.root, 0, offline=before), [])
        with self.assertRaisesRegex(AssertionError, "Visit counts"):
            handoff_test.agree_visits(self.root, 0)
        self.change(SWIFT, *clear)
        with self.assertRaisesRegex(AssertionError, "offline visits"):
            handoff_test.agree_visits(self.root, 0, offline=before)
        self.assertEqual(handoff_test.agree_visits(self.root, 0), [])

    def test_pending_visits_do_not_count_as_synced(self):
        self.record_visits()
        for client in range(1, 6):
            self.change(client, "UPDATE visits SET pending = 1 WHERE id = 'b'")
        with self.assertRaisesRegex(AssertionError, "pending"):
            handoff_test.agree_visits(self.root, 3)
        for client in range(1, 6):
            self.change(client, "UPDATE visits SET pending = 0 WHERE id = 'b'")
        self.change(2, "UPDATE visits SET pending = 2 WHERE id = 'a'")
        with self.assertRaisesRegex(AssertionError, "pending"):
            handoff_test.agree_visits(self.root, 3)

    def test_accepts_every_checkpoint_of_the_handoff(self):
        for count in (3, 5, len(ONLINE), len(OFFLINE), len(FALLBACK)):
            with self.subTest(count=count):
                self.write(FALLBACK[:count])
                handoff_test.agree(self.root, count)

    def test_rotated_round_requires_swift_to_open_and_windows_to_move(self):
        authors = [4, 4, 4, 5, 5, 1, 2, 3]
        for count in (3, 5, 8):
            self.write(authors[:count])
            handoff_test.agree(self.root, count, rotated=True)
        self.write(ONLINE)
        with self.assertRaisesRegex(AssertionError, "Unexpected local operations"):
            handoff_test.agree(self.root, 8, rotated=True)

    def disconnect(self, count):
        """Leave Swift at eight operations and one edit; the others reach count."""
        self.write(OFFLINE[:count])
        before = handoff_test.journal(self.folder(SWIFT))[: len(ONLINE)]
        self.change(
            SWIFT,
            *(f"DELETE FROM journal WHERE seq = {seq}" for seq in range(9, count + 1)),
            "INSERT INTO journal VALUES ('op-14', NULL, 1, NULL)",
        )
        return before

    def test_finds_the_same_offline_edit_until_its_confirmation(self):
        for count in (8, 10, 13):
            with self.subTest(count=count):
                before = self.disconnect(count)
                handoff_test.agree(self.root, count, swift_offline=True)
                edit = handoff_test.unsent(self.root, before)
                self.assertEqual(edit, (None, "op-14", 1, None))
        self.assertEqual(handoff_test.journal(self.folder(SWIFT)), [*before, edit])
        self.write(OFFLINE)
        handoff_test.agree(self.root, 14)
        handoff_test.confirmed(self.root, edit, 14)
        self.change(SWIFT, "UPDATE journal SET receipt = 14 WHERE seq = 14")
        handoff_test.confirmed(self.root, edit, 14)

    def test_numbers_the_offline_edit_after_earlier_edits_by_swift(self):
        before = self.disconnect(13)
        self.change(
            SWIFT,
            "UPDATE journal SET local_counter = 2 WHERE op = 'op-14'",
            "UPDATE journal SET local_counter = 1 WHERE seq = 3",
        )
        self.rejects_offline("Unexpected offline journal", before)
        before = handoff_test.journal(self.folder(SWIFT))[:8]
        self.assertEqual(handoff_test.unsent(self.root, before)[2], 2)

    def rejects_offline(self, reason, before):
        with self.assertRaisesRegex(AssertionError, reason):
            handoff_test.unsent(self.root, before)

    def test_rejects_any_other_offline_journal(self):
        changes = {
            "no edit": "DELETE FROM journal WHERE seq IS NULL",
            "second edit": "INSERT INTO journal VALUES ('extra', NULL, 2, NULL)",
            "later edit received": "INSERT INTO journal VALUES ('op-9', 9, NULL, NULL)",
            "earlier edit lost": "DELETE FROM journal WHERE seq = 8",
            "earlier edit replaced": "UPDATE journal SET op = 'other' WHERE seq = 3",
        }
        for name, statement in changes.items():
            with self.subTest(name):
                before = self.disconnect(13)
                self.change(SWIFT, statement)
                self.rejects_offline("Unexpected offline journal", before)

    def test_rejects_an_offline_edit_that_was_sent_or_misnumbered(self):
        for name, value in (("seq", 9), ("receipt", 14), ("local_counter", 9)):
            with self.subTest(name):
                before = self.disconnect(13)
                self.change(SWIFT, f"UPDATE journal SET {name} = {value} WHERE op = 'op-14'")
                self.rejects_offline("Unexpected offline edit", before)
        for client in range(1, 5):
            with self.subTest("already on another client", client=client):
                before = self.disconnect(13)
                self.change(client, "INSERT INTO journal VALUES ('op-14', 14, NULL, NULL)")
                self.rejects_offline("The offline edit reached another client", before)

    def test_rejects_another_operation_or_place_after_reconnect(self):
        edit = (None, "op-14", 1, None)
        changes = {
            "replaced": ["UPDATE journal SET op = 'other' WHERE seq = 14"],
            "renumbered": ["UPDATE journal SET local_counter = 2 WHERE seq = 14"],
            "unconfirmed": ["UPDATE journal SET seq = NULL, receipt = 14 WHERE seq = 14"],
            "wrong receipt": ["UPDATE journal SET receipt = 13 WHERE seq = 14"],
            "wrong place": [
                "UPDATE journal SET seq = 99 WHERE seq = 13",
                "UPDATE journal SET seq = 13 WHERE seq = 14",
                "UPDATE journal SET seq = 14 WHERE seq = 99",
            ],
        }
        for name, statements in changes.items():
            with self.subTest(name):
                self.write(OFFLINE)
                self.change(SWIFT, *statements)
                with self.assertRaisesRegex(AssertionError, "Unexpected confirmation"):
                    handoff_test.confirmed(self.root, edit, 14)

    def test_rejects_wrong_author_counters(self):
        self.write(OFFLINE)
        self.change(SWIFT, "UPDATE journal SET local_counter = 14 WHERE seq = 14")
        self.rejects("Unexpected author counters", 14)
        self.write(OFFLINE)
        self.change(
            4,
            "UPDATE journal SET local_counter = 99 WHERE seq = 1",
            "UPDATE journal SET local_counter = 1 WHERE seq = 2",
            "UPDATE journal SET local_counter = 2 WHERE seq = 1",
        )
        self.rejects("Unexpected author counters", 14)

    def test_accepts_a_waiting_edit_only_while_swift_is_offline(self):
        self.disconnect(10)
        handoff_test.agree(self.root, 10, swift_offline=True)
        self.rejects("Journal lengths", 10)

    def test_rejects_a_wrong_author(self):
        for authors in (ONLINE, OFFLINE):
            for seq, author in enumerate(authors, 1):
                other = author % 5 + 1
                with self.subTest(count=len(authors), seq=seq):
                    self.write([*authors[: seq - 1], other, *authors[seq:]])
                    self.rejects("Unexpected local operations", len(authors))

    def test_rejects_two_clients_claiming_the_same_edit(self):
        self.write(OFFLINE)
        self.change(2, "UPDATE journal SET local_counter = 14 WHERE seq = 14")
        self.rejects("Unexpected local operations", len(OFFLINE))

    def test_rejects_a_different_order_on_any_client(self):
        for client in range(1, 6):
            with self.subTest(client=client):
                self.write(ONLINE)
                # Both edits come from Kotlin, so only their order can differ.
                self.swap(client, 1, 2)
                self.rejects("Journal lengths", len(ONLINE))

    def test_rejects_the_same_wrong_order_on_every_client(self):
        self.write(ONLINE)
        for client in range(1, 6):
            self.swap(client, 6, 7)
        self.rejects("Unexpected local operations", len(ONLINE))

    def test_rejects_the_offline_edit_missing_after_reconnect(self):
        for client in range(1, 6):
            with self.subTest(client=client):
                self.write(OFFLINE)
                self.change(client, "DELETE FROM journal WHERE seq = 14")
                self.rejects("Journal lengths", len(OFFLINE))
        with self.subTest("still unconfirmed on Swift"):
            self.write(OFFLINE)
            self.change(SWIFT, "UPDATE journal SET seq = NULL WHERE seq = 14")
            self.rejects("Journal lengths", len(OFFLINE))
        with self.subTest("missing everywhere"):
            self.write(OFFLINE[:-1])
            self.rejects("Journal lengths", len(OFFLINE))

    def test_rejects_edits_swift_missed_while_offline(self):
        for seq in range(9, 14):
            with self.subTest(seq=seq):
                self.write(OFFLINE)
                self.change(SWIFT, f"DELETE FROM journal WHERE seq = {seq}")
                self.rejects("Journal lengths", len(OFFLINE))

    def test_rejects_an_omission_on_a_connected_client_while_swift_is_offline(self):
        for client in range(1, 5):
            with self.subTest(client=client):
                self.write(OFFLINE[:10])
                self.change(client, "DELETE FROM journal WHERE seq = 10")
                self.rejects("Journal lengths", 10, swift_offline=True)


class HandoffSidebar(unittest.TestCase):
    def test_waits_until_the_desktop_shows_the_new_row(self):
        frames = iter(["", "Ledger", "Ledger\nVoyage"])
        seen = []

        def sidebar(index):
            seen.append(index)
            return next(frames)

        with patch.object(handoff_test.time, "sleep"):
            handoff_test.wait_for_tab(sidebar, 2, "Voyage")
        self.assertEqual(seen, [2, 2, 2])

    def test_rejects_a_different_tab_with_a_similar_label(self):
        with patch.object(handoff_test, "wait_for", once), self.assertRaisesRegex(
            AssertionError, "Ledgerbook"
        ):
            handoff_test.wait_for_tab(lambda _: "Ledgerbook", 0, "Ledger")


class EngineFallback(unittest.TestCase):
    SHOWN = (
        "Rendering engine\nRunning in Chromium 158.0.8127.108. Requested\n"
        "engine is Gecko. Switching opens a new session\n"
    )

    def run_engines(self, panel):
        loads, calls = [], []
        order = iter(["Gecko", "Gecko", "Chromium"])

        def press(*keys):
            loads.append((4, next(order)))

        with (
            patch.object(handoff_test, "wait_for", once),
            patch.object(handoff_test.time, "sleep"),
        ):
            row = handoff_test.engines(
                "http://test", loads, calls.append, calls.append, press,
                lambda *_: None, lambda: calls.append("settled"),
                lambda n: calls.append(f"panel {n}") or panel,
                lambda n: calls.append(f"sidebar {n}") or "Logbook\nCompass",
            )
        return row, calls

    def test_reads_the_third_window_before_the_final_journal_check(self):
        row, calls = self.run_engines(self.SHOWN)
        self.assertEqual(row["fallback_requested"], "Gecko")
        self.assertEqual(calls.count("panel 2"), 1)
        self.assertEqual(
            calls[calls.index("settled") + 1 : calls.index(0)],
            ["sidebar 0", "sidebar 1", "sidebar 2"],
        )
        self.assertIn("settled", calls[calls.index("panel 2") :])

    def test_rejects_chromium_without_a_visible_gecko_request(self):
        for words in (
            "Running in Chromium 158.0.8127.108. Switching opens a new session\nGecko Other devices",
            "Running in Chromium. Requested engine is WebKit.",
            "Running in Gecko 150.0.",
            "This preference follows the tab to your other devices.",
            "",
        ):
            with (
                self.subTest(words),
                self.assertRaisesRegex(AssertionError, "did not show Gecko as the requested engine"),
            ):
                self.run_engines(words)


if __name__ == "__main__":
    unittest.main()
