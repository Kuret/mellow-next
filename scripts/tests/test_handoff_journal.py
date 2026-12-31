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
                    " (op TEXT PRIMARY KEY, seq INTEGER UNIQUE, local_counter INTEGER UNIQUE)"
                )
                db.executemany(
                    "INSERT INTO journal VALUES (?, ?, ?)",
                    [
                        (f"op-{seq}", seq, seq if author == client else None)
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

    def test_accepts_every_checkpoint_of_both_rounds(self):
        for count in (3, 5, len(ONLINE), len(OFFLINE)):
            with self.subTest(count=count):
                self.write(OFFLINE[:count])
                handoff_test.agree(self.root, count)

    def test_accepts_a_waiting_edit_only_while_swift_is_offline(self):
        self.write(OFFLINE[:10])
        self.change(
            SWIFT,
            "DELETE FROM journal WHERE seq = 9",
            "DELETE FROM journal WHERE seq = 10",
            "INSERT INTO journal VALUES ('op-14', NULL, 1)",
        )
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


if __name__ == "__main__":
    unittest.main()
