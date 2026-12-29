#!/usr/bin/env python3
"""Restart Mellow Next on a private Sway seat while replacing the virtual keyboard."""

import argparse
import tempfile
from pathlib import Path

from wayland_test import BIN, checked, close_window, private_display, wait_for, windows


def run(root, launches):
    with private_display(root, 2, 720, 918) as (start, profiles):
        for number in range(launches):
            child = start(
                "peer-1",
                BIN / "mellow-desktop",
                "--data",
                root / "browser",
                "--profile",
                profiles / "peer-1.mellow.json",
            )

            def showing(fullscreen, process=child):
                if process.poll() is not None:
                    raise RuntimeError(
                        "The browser exited before receiving keyboard input."
                    )
                return any(
                    w["pid"] == process.pid and bool(w["fullscreen_mode"]) == fullscreen
                    for w in windows("app.mellownext")
                )

            wait_for(lambda showing=showing: showing(False))
            # Each wtype instance supplies its own keymap. When it exits,
            # Sway can deliver a modifier event to the next window before
            # that window has a usable map. Verify both transitions.
            for fullscreen in [True, False]:
                checked("wtype", "-s", "200", "-k", "F11")
                wait_for(lambda showing=showing, state=fullscreen: showing(state))
            close_window(child.pid)
            if child.wait(timeout=10) != 0:
                raise RuntimeError("The browser failed to close cleanly.")
            wait_for(lambda: not windows("app.mellownext"))
            print(f"F11 entered and left full screen on launch {number + 1}.")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--launches", type=int, default=5)
    options = cli.parse_args()
    if options.launches < 2:
        cli.error("Use at least two launches.")
    with tempfile.TemporaryDirectory(prefix="keyboard-") as directory:
        run(Path(directory).resolve(), options.launches)
