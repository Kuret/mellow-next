"""Cross-platform handoff on the private X display of cross-timing.py."""

import json
import select
import sqlite3
import subprocess as sp
import time
from contextlib import closing, contextmanager

from wayland_test import ROOT, checked, wait_for


@contextmanager
def peer(root, number, command):
    folder = root / f"store-{number}"
    profile = root / "profiles" / f"peer-{number}.mellow.json"
    with sp.Popen(
        [*command, folder, profile], stdin=sp.PIPE, stdout=sp.PIPE, text=True
    ) as child:
        def request(line=None):
            step = line.split()[0] if line else "connect"
            if line:
                child.stdin.write(line + "\n")
                child.stdin.flush()
            if not select.select([child.stdout], [], [], 30)[0]:
                raise TimeoutError(number, step)
            if child.stdout.readline().strip() != ("OK" if line else "READY"):
                raise RuntimeError("The binding did not confirm the step.", number, step)

        try:
            request()
            yield request
            request("done")
            if child.wait(timeout=10) != 0:
                raise RuntimeError("The binding stopped unexpectedly.", number)
        finally:
            if child.poll() is None:
                child.kill()


def journal(folder):
    # The relay never sees the tab metadata. Compare just the durable operation
    # ids and order on the five disposable replicas, including unconfirmed edits.
    (path,) = folder.glob("*.sqlite")
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=1)) as db:
        return db.execute("SELECT seq, op, local_counter IS NOT NULL FROM journal ORDER BY seq").fetchall()


def agree(root, count, *, swift_offline=False):
    # Windows closes, the two Linux windows move and rename, Kotlin creates,
    # and Swift contributes the offline rename only after it reconnects.
    authors = [4, 4, 4, 4, 4, 2, 3, 1, 4, 4, 2, 3, 1, 5][:count]
    stores = [root / "wine/drive_c/Profile1", *(root / f"store-{n}" for n in range(2, 6))]
    if swift_offline:
        stores.pop()

    def converged():
        rows = [journal(store) for store in stores]
        return (
            len(rows[0]) == count
            and all(
                [(seq, op) for seq, op, _ in row] == [(seq, op) for seq, op, _ in rows[0]]
                for row in rows[1:]
            )
            and [seq for seq, _, _ in rows[0]] == list(range(1, count + 1))
        )

    try:
        wait_for(converged, seconds=15)
    except TimeoutError:
        raise AssertionError("Journal lengths", [len(journal(s)) for s in stores], count)
    for client, store in enumerate(stores, 1):
        actual = [seq for seq, _, local in journal(store) if local]
        expected = [seq for seq, author in enumerate(authors, 1) if author == client]
        if actual != expected:
            raise AssertionError("Unexpected local operations", client, actual, expected)


def exercise(root, article, focus, title, key, finder, trace):
    base, loads = article
    java = [
        "java",
        f"-Djna.library.path={ROOT / 'target/debug'}",
        "-cp",
        (ROOT / "android/app/build/handoff/classpath").read_text(),
        "app.mellownext.lab.LabPeer",
    ]
    swift = [ROOT / "target/swift-smoke/smoke", "--peer"]
    windows, mover, editor = range(3)

    def shown(index, label):
        expected = label + " · Mellow Next" if label else "Mellow Next"
        try:
            wait_for(lambda: title(index, expected), seconds=15)
        except TimeoutError:
            raise AssertionError("Unexpected window title", index, expected)

    def press(*keys):
        for name in keys:
            key(name)
            time.sleep(0.13)

    with peer(root, 4, java) as phone, peer(root, 5, swift) as watch:
        phone("space Survey")
        ledger = base + "/trail-1"
        phone(f"open {ledger} Ledger")
        watch(f"check home Ledger {ledger}")
        agree(root, 3)
        assert not loads, loads
        for index in range(3):
            shown(index, "")
            focus(index)
            press("ctrl+1")
            shown(index, "Ledger")
        wait_for(lambda: len(loads) >= 3, seconds=30)
        readings = []
        for number, offline in [(2, False), (3, True)]:
            if offline:
                watch("offline")
                watch("rename Ledger Logbook")
            url = f"{base}/trail-{number}"
            phone(f"open {url} Voyage")
            phone("check home Voyage Voyage")
            if not offline:
                watch(f"check home Voyage {url}")
            agree(root, 10 if offline else 5, swift_offline=offline)
            for index in range(3):
                shown(index, "Ledger")
            assert not any(n == number for n, _ in loads), loads

            focus(mover)
            press("ctrl+2")
            shown(mover, "Voyage")
            finder("> move to")
            press("Return", "Down", "Return")
            phone("check Survey Voyage Voyage")
            if not offline:
                watch(f"check Survey Voyage {url}")
            shown(mover, "Voyage")
            shown(editor, "Ledger")
            focus(editor)
            press("ctrl+shift+Page_Down", "ctrl+1")
            shown(editor, "Voyage")
            press("F2")
            checked("xdotool", "type", "--delay", "18", "Harbor")
            press("Return")
            phone("check Survey Voyage Harbor")
            if not offline:
                watch(f"check Survey Harbor {url}")
            shown(mover, "Harbor")
            shown(editor, "Harbor")
            shown(windows, "Ledger")
            focus(windows)
            press("ctrl+shift+Page_Down", "ctrl+1")
            shown(windows, "Harbor")
            wait_for(lambda: sum(n == number for n, _ in loads) >= 3, seconds=30)
            press("ctrl+w")
            phone("gone Voyage")
            for index in range(3):
                shown(index, "")
                focus(index)
                press("ctrl+shift+Page_Up", "ctrl+1")
                shown(index, "Ledger")

            name = "Ledger"
            if offline:
                watch("online")
                name = "Logbook"
            watch(f"check home {name} {ledger}")
            watch(f"gone {url}")
            phone(f"check home Ledger {name}")
            for index in range(3):
                shown(index, name)
            # One Space, two edits per open, a move, a rename and a close.
            # The offline phone contributes one further rename on reconnect.
            count = 14 if offline else 8
            agree(root, count)
            fetches = sum(n == number for n, _ in loads)
            assert fetches == 3, loads
            row = dict(swift_offline=offline, operations=count, page_requests=fetches)
            readings.append(row)
            print(json.dumps(row), file=trace, flush=True)
        return readings
