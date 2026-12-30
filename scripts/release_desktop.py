"""Verify the update settings compiled into a desktop executable."""

import mmap


def check_distribution(executable, channel, build, root):
    # This detects packaging mistakes. Authentication still requires a
    # trusted build, code signing where applicable and signed TUF metadata.
    expected = f"MellowRelease/v1/{channel}/{build}/{len(root)}\n".encode() + root
    with executable.open("rb") as stream:
        if stream.read(1):
            with mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as app:
                if app.find(expected) >= 0:
                    return
    raise ValueError(
        f"Rebuild {executable.name} with the expected channel, build number and release root."
    )
