"""Exercise the actual hidden-input prompts using only disposable fixtures."""

import sys
from pathlib import Path

import pexpect


def verify(program, backup, target, endpoint, code_path, mode=None):
    code = Path(code_path).read_bytes().strip()
    password = b"Evening at the test station"
    replacement = b"Morning on the new platform"
    if not code.startswith(b"mellow-recovery-v1:"):
        raise ValueError("Missing recovery code.")
    key = Path(target).parent / "space-key"
    verified = b"Verified 105 edits in 2 streams."
    secret = (b"Recovery code: ", code)
    space = (b"Password for Protected Space 1: ", password)
    update = (b"New password for Protected Space 1: ", replacement)
    confirm = b"Confirm the new password: "
    observed = bytearray()

    def run(args, prompts, result=verified, *, fail=False):
        child = pexpect.spawn(program, list(map(str, args)), timeout=30)
        current = bytearray()
        try:
            for prompt, value in prompts:
                child.expect_exact(prompt)
                current.extend(child.before)
                if not child.waitnoecho(timeout=3):
                    raise ValueError("The terminal still echoes input.")
                child.sendline(value)
            child.expect(pexpect.EOF)
            current.extend(child.before)
        finally:
            child.close(force=True)
        if (
            child.exitstatus is None
            or (child.exitstatus == 0) == fail
            or result not in current
        ):
            raise ValueError("Unexpected restore result.")
        observed.extend(current)

    original = Path(backup).read_bytes()
    run([backup, "--check"], [secret, space])
    run([backup, "--save-space-key", 1, key], [secret, space], b"Space key saved.")
    contents = key.read_bytes().strip()
    if not contents.startswith(b"mellow-space-backup-v1:1:") or key.stat().st_mode & 0o077:
        raise ValueError("Invalid Space key file.")
    run([backup, "--check", "--space-key", key], [secret])
    args = [backup, target]
    if mode == "--direct":
        args += [mode, endpoint, "--space-key", key]
        run(
            args, [secret, update, (confirm, password)], b"match", fail=True
        )
        if Path(target).exists():
            raise ValueError("A failed restore left a directory.")
        run(args, [secret, update, (confirm, replacement)])
    else:
        run([*args, endpoint], [secret, space])
    fresh = (Path(target) / "recovery-code.txt").read_bytes().strip()
    if not fresh.startswith(b"mellow-recovery-v1:") or fresh == code:
        raise ValueError("No replacement code.")
    rebuilt = Path(target) / "relay" / "relay.sqlite"
    new_code = (secret[0], fresh)
    run([rebuilt, "--check", "--space-key", key], [new_code], b"key file", fail=True)
    run(
        [rebuilt, "--check"],
        [new_code, (space[0], replacement if mode == "--direct" else password)],
    )
    if any(value in observed for value in (code, password, fresh, contents, replacement)):
        raise ValueError("The terminal printed sensitive input.")
    if original != Path(backup).read_bytes():
        raise ValueError("The backup changed during recovery.")


if __name__ == "__main__":
    try:
        verify(*sys.argv[1:])
    except (OSError, ValueError, pexpect.ExceptionPexpect):
        # Never let a pexpect traceback expose terminal buffers.
        raise SystemExit("The disposable offline restore test failed.") from None
    print("The encrypted backup and restored copy passed. All prompts hid the input.")
