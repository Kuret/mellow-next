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
                raise RuntimeError("The binding exited with an error.", number)
        finally:
            if child.poll() is None:
                child.kill()


def client_stores(root):
    return [root / "wine/drive_c/Profile1", *(root / f"store-{n}" for n in range(2, 6))]


def read_rows(folder, statement):
    (path,) = folder.glob("*.sqlite")
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=1)) as db:
        return db.execute(statement).fetchall()


def journal(folder):
    # The relay never sees the tab metadata. Compare just the durable operation
    # ids and order on the five disposable replicas, including unconfirmed edits.
    # Those have no sequence yet and follow the confirmed ones in author order.
    return read_rows(
        folder,
        "SELECT seq, op, local_counter, receipt FROM journal"
        " ORDER BY seq IS NULL, seq, local_counter",
    )


def unsent(root, before):
    """Return the one edit Swift made offline, on top of its earlier journal."""
    rows = journal(root / "store-5")
    if rows[:-1] != before or len(rows) != len(before) + 1:
        raise AssertionError("Unexpected offline journal", before, rows)
    seq, op, counter, receipt = rows[-1]
    # Counters number a device's own edits from one, apart from the sequence.
    mine = 1 + sum(local is not None for _, _, local, _ in before)
    if (seq, counter, receipt) != (None, mine, None):
        raise AssertionError("Unexpected offline edit", rows[-1], mine)
    for store in client_stores(root)[:-1]:
        if any(other == op for _, other, _, _ in journal(store)):
            raise AssertionError("The offline edit reached another client", store.name, op)
    return rows[-1]


def confirmed(root, edit, position):
    """Check that the relay placed that same edit, without a replacement."""
    _, op, counter, _ = edit
    rows = [row for row in journal(root / "store-5") if row[1] == op or row[0] == position]
    # A receipt is optional, but it can only name the final position.
    if rows not in ([(position, op, counter, None)], [(position, op, counter, position)]):
        raise AssertionError("Unexpected confirmation", edit, position, rows)


def agree(root, count, *, swift_offline=False, rotated=False):
    # Both runs start with a Space and a named reference tab from Kotlin.
    # Each handoff then opens and names a tab, moves it, renames it and closes it.
    if rotated:
        authors = [4, 4, 4, 5, 5, 1, 2, 3]
    else:
        authors = [4, 4, 4, 4, 4, 2, 3, 1, 4, 4, 2, 3, 1, 5, 4, 4, 4]
    authors = authors[:count]
    stores = client_stores(root)
    if swift_offline:
        stores.pop()

    def converged():
        rows = [journal(store) for store in stores]
        return (
            len(rows[0]) == count
            and len({entry[1] for entry in rows[0]}) == count
            and all(
                [entry[:2] for entry in row] == [entry[:2] for entry in rows[0]]
                for row in rows[1:]
            )
            and [entry[0] for entry in rows[0]] == list(range(1, count + 1))
        )

    try:
        wait_for(converged, seconds=15)
    except TimeoutError:
        raise AssertionError("Journal lengths", [len(journal(s)) for s in stores], count)
    for client, store in enumerate(stores, 1):
        local = [(seq, counter) for seq, _, counter, _ in journal(store) if counter is not None]
        actual = [seq for seq, _ in local]
        expected = [seq for seq, author in enumerate(authors, 1) if author == client]
        if actual != expected:
            raise AssertionError("Unexpected local operations", client, actual, expected)
        counters = [counter for _, counter in local]
        if counters != list(range(1, len(expected) + 1)):
            raise AssertionError("Unexpected author counters", client, counters)


def agree_visits(root, count, *, offline=None):
    # The desktop clients each load the same address once per round.
    # The other two receive the visits without loading the page. Local
    # ciphertext differs, so compare only visit IDs and upload status.
    def visits(folder):
        return read_rows(folder, "SELECT id, pending FROM visits ORDER BY id")

    stores = client_stores(root)
    rows = []

    def converged():
        nonlocal rows
        rows = [visits(store) for store in stores]
        if offline is not None and rows[-1] != offline:
            raise AssertionError("Unexpected offline visits")
        online = rows if offline is None else rows[:-1]
        return (
            len(online[0]) == count
            and not any(pending for _, pending in online[0])
            and all(row == online[0] for row in online[1:])
        )

    try:
        wait_for(converged, seconds=15)
    except TimeoutError:
        raise AssertionError(
            "Visit counts", [len(row) for row in rows], "expected", count,
            "pending", [sum(bool(pending) for _, pending in row) for row in rows],
            "distinct histories", len({tuple(row) for row in rows}),
        ) from None
    return rows[0]


def clear_visits(root, loads, watch, focus, press):
    before = agree_visits(root, 12)
    watch("offline")
    focus(0)
    # This Space has no closed tabs or offline addresses. In the Windows
    # History menu select Clear history, then confirm in the next menu.
    press("ctrl+h", "Home", "Down", "Down", "Down", "Return", "Return")
    agree_visits(root, 0, offline=before)

    # A real reload of the same URL after the clear must be a new visit.
    count = len(loads)
    focus(1)
    press("ctrl+r")
    after = agree_visits(root, 1, offline=before)
    if after[0] in before or loads[count:] != [(4, "Gecko")]:
        raise AssertionError("Unexpected visit after clearing history", loads[count:])
    watch("online")
    if agree_visits(root, 1) != after:
        raise AssertionError("Unexpected visits after reconnecting")
    agree(root, 17)


def shows_fallback(words):
    """Whether the engine menu names Chromium as running and Gecko as requested."""
    line = "".join(words.lower().split())
    return "runninginchromium" in line and "requestedengineisgecko" in line


def wait_for_tab(sidebar, index, label):
    # The journal can commit before the next GPUI frame. Confirm the tab
    # is actually on screen before sending a single selection shortcut.
    last = ""

    def visible():
        nonlocal last
        last = sidebar(index)
        return label.casefold() in last.casefold().split()

    try:
        wait_for(visible, seconds=15)
    except TimeoutError:
        raise AssertionError("The sidebar did not show the expected tab.", index, label, last)


def exercise(root, article, focus, window_name, key, finder, trace, panel, sidebar, *, rotated=False):
    base, loads = article
    java = [
        "java",
        f"-Djna.library.path={ROOT / 'target/debug'}",
        "-cp",
        (ROOT / "android/app/build/handoff/classpath").read_text(),
        "app.mellownext.lab.LabPeer",
    ]
    swift = [ROOT / "target/swift-smoke/smoke", "--peer"]
    mover, editor, closer = (0, 1, 2) if rotated else (1, 2, 0)

    def shown(index, label):
        expected = label + " · Mellow Next" if label else "Mellow Next"
        try:
            wait_for(lambda: window_name(index) == expected, seconds=15)
        except TimeoutError:
            raise AssertionError(
                "Unexpected window title", index, expected, window_name(index), sidebar(index)
            )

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
        for index in range(3):
            wait_for_tab(sidebar, index, "Ledger")
            shown(index, "")
        assert not loads, loads
        for index in range(3):
            focus(index)
            press("ctrl+1")
            shown(index, "Ledger")
        wait_for(lambda: len(loads) >= 3, seconds=30)
        assert [n for n, _ in loads] == [1, 1, 1], loads
        readings = []
        rounds = [(2, False)] if rotated else [(2, False), (3, True)]
        for number, offline in rounds:
            if offline:
                before = journal(root / "store-5")
                if len(before) != 8:
                    raise AssertionError("Unexpected journal before going offline", before)
                watch("offline")
                watch("rename Ledger Logbook")
                edit = unsent(root, before)
            url = f"{base}/trail-{number}"
            if rotated:
                watch(f"open {url} Voyage")
                phone(f"observe {url} Voyage")
            else:
                phone(f"open {url} Voyage")
            phone("check home Voyage Voyage")
            if not offline:
                watch(f"check home Voyage {url}")
            agree(root, 10 if offline else 5, swift_offline=offline, rotated=rotated)
            for index in range(3):
                wait_for_tab(sidebar, index, "Voyage")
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
            shown(closer, "Ledger")
            focus(closer)
            press("ctrl+shift+Page_Down", "ctrl+1")
            shown(closer, "Harbor")
            wait_for(lambda page=number: sum(n == page for n, _ in loads) >= 3, seconds=30)
            press("ctrl+w")
            phone("gone Voyage")
            for index in range(3):
                shown(index, "")
                focus(index)
                press("ctrl+shift+Page_Up", "ctrl+1")
                shown(index, "Ledger")

            name = "Ledger"
            if offline:
                # The others finished the round while Swift kept its one edit.
                agree(root, 13, swift_offline=True)
                if unsent(root, before) != edit:
                    raise AssertionError("The offline edit changed", edit)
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
            agree(root, count, rotated=rotated)
            if offline:
                confirmed(root, edit, count)
            fetches = sum(n == number for n, _ in loads)
            assert fetches == 3, loads
            row = {"swift_offline": offline, "operations": count, "page_requests": fetches}
            if rotated:
                row["rotated"] = True
            readings.append(row)
            print(json.dumps(row), file=trace, flush=True)
        agree_visits(root, 6 if rotated else 9)
        if rotated:
            return readings
        readings.append(
            engines(base, loads, phone, focus, press, shown, lambda: agree(root, 17), panel, sidebar)
        )
        clear_visits(root, loads, watch, focus, press)
        print(json.dumps(readings[-1]), file=trace, flush=True)
        return readings


def engines(base, loads, phone, focus, press, shown, settled, panel, sidebar):
    # Only the phone writes: an open, its rename and one Gecko preference.
    # Every replica holds the preference before any desktop starts a page,
    # and each desktop loads alone, so the order of the user agents names
    # the desktop. The last one was started without a Gecko helper.
    phone(f"open {base}/trail-4 Compass")
    phone("engine Compass Gecko")
    settled()
    expected = ["Gecko", "Gecko", "Chromium"]

    def seen():
        return [engine for n, engine in loads if n == 4]

    for index in range(3):
        wait_for_tab(sidebar, index, "Compass")
    assert not seen(), loads
    for index in range(3):
        focus(index)
        press("ctrl+2")
        shown(index, "Compass")
        try:
            wait_for(lambda i=index: len(seen()) > i, seconds=45)
        except TimeoutError:
            raise AssertionError("No page request", index, seen())
        assert seen() == expected[: index + 1], (index, seen())
    # Without Gecko this window would load Chromium under any preference. Its
    # own menu must name the request too. No default is set in this test, so
    # Gecko can only come from the tab.
    words = []

    def explained():
        words.append(panel(2))
        return shows_fallback(words[-1])

    try:
        wait_for(explained, seconds=15)
    except TimeoutError:
        raise AssertionError("The third window did not show Gecko as the requested engine", words[-1:])
    # The fallback is local. No desktop wrote an edit, and the preference
    # the phone reads back is still Gecko.
    time.sleep(1)
    settled()
    phone("check-engine Compass Gecko")
    settled()
    assert seen() == expected, seen()
    return {
        "engine_preference": "Gecko",
        "page_engines": seen(),
        "fallback_requested": "Gecko",
        "operations": 17,
    }
