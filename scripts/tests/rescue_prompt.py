"""Exercise the actual hidden-input prompts using only disposable fixtures."""

import sys
from pathlib import Path

import pexpect


def verify(program, backup, target, endpoint, code_path, mode=None):
    code = Path(code_path).read_bytes().strip()
    password = b"Evening at the test station"
    if not code.startswith(b"mellow-recovery-v1:"):
        raise ValueError("Missing recovery code.")
    args = [backup, target]
    if mode == "--direct":
        args.append(mode)
    child = pexpect.spawn(program, [*args, endpoint], timeout=30)
    observed = b""
    try:
        for prompt, secret in (
            (b"Recovery code: ", code),
            (rb"Password for Space [0-9a-f-]+: ", password),
        ):
            child.expect(prompt)
            observed += child.before
            if not child.waitnoecho(timeout=3):
                raise ValueError("The terminal still echoes input.")
            child.sendline(secret)
        child.expect(pexpect.EOF)
        observed += child.before
    finally:
        child.close(force=True)
    if child.exitstatus != 0 or b"Verified 105 edits in 2 streams." not in observed:
        raise ValueError("Recovery failed.")
    fresh = (Path(target) / "recovery-code.txt").read_bytes().strip()
    if not fresh.startswith(b"mellow-recovery-v1:") or fresh == code:
        raise ValueError("No replacement code.")
    if any(secret in observed for secret in (code, password, fresh)):
        raise ValueError("The terminal printed sensitive input.")


if __name__ == "__main__":
    try:
        verify(*sys.argv[1:])
    except (OSError, ValueError, pexpect.ExceptionPexpect):
        # Never let a pexpect traceback expose terminal buffers.
        raise SystemExit("The disposable offline restore test failed.") from None
    print("Both prompts hid the input. Recovery issued a new code.")
