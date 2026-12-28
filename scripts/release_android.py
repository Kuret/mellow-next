"""Check the signed Android manifest independently of the release file name."""

import re
import subprocess


def manifest_version(badging):
    match = re.match(
        rb"package: name='app\.mellownext' versionCode='([1-9][0-9]{0,9})' ", badging
    )
    if not match or int(match[1]) > 2_100_000_000:
        raise ValueError("Choose a personal Android APK with a valid version code.")
    return int(match[1])


def version_code(apk):
    return manifest_version(subprocess.check_output(["aapt2", "dump", "badging", apk]))
