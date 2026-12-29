"""Correlate one visible edit across local test processes on the same Linux clock."""

import os
import re
import uuid
from contextlib import ExitStack, contextmanager

MARK = re.compile(
    rb"mellow-stage-v1 (saved|relayed|applied) ([0-9a-f]{32}) ([0-9]{1,20})\n"
)
VARIABLE = "MELLOW_LOCAL_STAGES"


@contextmanager
def stage_capture(root, enabled):
    if not enabled:
        yield None
        return
    key = os.environ.get(VARIABLE)
    os.environ[VARIABLE] = uuid.uuid4().hex
    try:
        with ExitStack() as stack:
            yield StageCapture(root, stack)
    finally:
        if key is None:
            del os.environ[VARIABLE]
        else:
            os.environ[VARIABLE] = key


def marks(stream, start, end):
    # A child may still be writing a different operation. Read its last
    # (partial) line again at the next observation.
    while True:
        position = stream.tell()
        line = stream.readline()
        if not line.endswith(b"\n"):
            stream.seek(position)
            return
        if match := MARK.fullmatch(line):
            event, tag, raw = match.groups()
            at = int(raw)
            if start <= at <= end:
                yield event, tag, at


def once(values, message):
    if len(values) != 1:
        raise ValueError(f"{message} Found {len(values)}.")
    return values[0]


class StageCapture:
    def __init__(self, root, stack):
        self.root = root
        self.stack = stack

    def attach(self, browsers, peers):
        # The compositor can place the windows in any order.
        order = [window["pid"] for window in peers]
        if len(order) != len(browsers) or set(order) != set(browsers):
            raise ValueError("Each test window needs its own browser process.")
        index = {pid: i for i, pid in enumerate(browsers, 1)}

        def open_log(name):
            return self.stack.enter_context((self.root / name).open("rb"))

        self.relay = open_log("relay")
        self.clients = [open_log(f"peer-{index[pid]}") for pid in order]

    def observe(self, record, start, end):
        sender = record["sender"] - 1
        frames = record["presented_us"]
        logs = [list(marks(stream, start, end)) for stream in self.clients]
        relay = list(marks(self.relay, start, end))
        # Open may also trigger a title change after the first frame.
        # Fail on ambiguous edits rather than picking the fastest one.
        op, saved = once(
            [
                (tag, at)
                for event, tag, at in logs[sender]
                if event == b"saved" and (at - start) // 1000 <= frames[sender]
            ],
            "Expected one local save before the sender's first frame. "
            "Build both test binaries with mellow-wire/local-stages.",
        )
        record["saved_us"] = (saved - start) // 1000
        committed = once(
            [at for event, tag, at in relay if event == b"relayed" and tag == op],
            "Expected one relay commit for the saved edit.",
        )
        if committed < saved:
            raise ValueError("The relay timestamp precedes the local save.")
        record["relay_us"] = (committed - start) // 1000
        record["save_to_relay_us"] = (committed - saved) // 1000
        apply = [None] * len(logs)
        record["applied_us"] = apply
        for i, events in enumerate(logs):
            if i == sender:
                continue
            received = once(
                [at for event, tag, at in events if event == b"applied" and tag == op],
                f"Expected peer {i + 1} to apply the edit once.",
            )
            elapsed = (received - start) // 1000
            if received < committed or elapsed > frames[i]:
                raise ValueError(
                    f"Peer {i + 1} applied the edit outside the measured interval."
                )
            apply[i] = elapsed

        record["last_apply_us"] = max(t for t in apply if t is not None)
        record["max_paint_delay_us"] = max(
            frames[i] - t for i, t in enumerate(apply) if t is not None
        )
