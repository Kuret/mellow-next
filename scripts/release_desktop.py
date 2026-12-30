"""Verify the update settings compiled into a desktop executable."""


def check_distribution(executable, channel, build, root):
    with executable.open("rb") as stream:
        check_stream(stream, executable.name, channel, build, root)


def check_stream(stream, name, channel, build, root):
    # This detects packaging mistakes. Authentication still requires a
    # trusted build, code signing where applicable and signed TUF metadata.
    expected = f"MellowRelease/v1/{channel}/{build}/{len(root)}\n".encode() + root
    tail = b""
    while chunk := stream.read(1024 * 1024):
        data = tail + chunk
        if expected in data:
            return
        tail = data[-(len(expected) - 1) :]
    raise ValueError(
        f"Rebuild {name} with the expected channel, build number and release root."
    )
