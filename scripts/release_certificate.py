"""Normalize certificate fingerprints from the trusted signing records."""

import re


def fingerprint(value):
    """Allow a SHA-256 fingerprint with or without colons."""
    if not re.fullmatch(
        r"[a-fA-F0-9]{64}|(?:[a-fA-F0-9]{2}:){31}[a-fA-F0-9]{2}", value
    ):
        raise ValueError(
            "Use the SHA-256 fingerprint of the trusted signing certificate."
        )
    return value.replace(":", "").lower()
