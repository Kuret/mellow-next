"""Check the signed Android manifest independently of the release file name."""

import hashlib
import re
import ssl
import subprocess
import zipfile
from xml.etree import ElementTree


def manifest_version(badging):
    match = re.match(
        rb"package: name='app\.mellownext' versionCode='([1-9][0-9]{0,9})' ", badging
    )
    if not match or int(match[1]) > 2_100_000_000:
        raise ValueError("Choose a personal Android APK with a valid version code.")
    return int(match[1])


def version_code(apk):
    return manifest_version(subprocess.check_output(["aapt2", "dump", "badging", apk]))


ANDROID = "{http://schemas.android.com/apk/res/android}"
ARCHITECTURES = {
    "arm64-v8a": "elf64-littleaarch64",
    "x86_64": "elf64-x86-64",
}
REQUIRED = {
    "libmellow_session.so",
    "libmellow_android_update.so",
    "libxul.so",
    "libjnidispatch.so",
}


def fingerprint(value):
    """Allow a 32-byte keytool fingerprint or the plain apksigner format."""
    if not re.fullmatch(
        r"[a-fA-F0-9]{64}|(?:[a-fA-F0-9]{2}:){31}[a-fA-F0-9]{2}", value
    ):
        raise ValueError(
            "Use the SHA-256 fingerprint of the trusted Android signing certificate."
        )
    return value.replace(":", "").lower()


def require_certificate(verified, expected):
    # apksigner verifies the APK first. Compare the DER certificate, never
    # a free-form display name or a public-key hash. Reject rotated keys.
    blocks = re.findall(
        r"^-----BEGIN CERTIFICATE-----$[a-zA-Z0-9\s+/=]+^-----END CERTIFICATE-----$",
        verified,
        re.MULTILINE,
    )
    signers = {
        hashlib.sha256(ssl.PEM_cert_to_DER_cert(block)).hexdigest() for block in blocks
    }
    if signers != {fingerprint(expected)} or not re.search(
        r"^Number of signers: 1$", verified, re.MULTILINE
    ):
        raise ValueError("The APK must have the expected Android signing certificate.")


def stable_manifest(xml, build):
    try:
        root = ElementTree.fromstring(xml)
    except ElementTree.ParseError as error:
        raise ValueError("Couldn’t read the Android manifest.") from error
    if (
        root.tag != "manifest"
        or root.get("package") != "app.mellownext"
        or root.get(ANDROID + "versionCode") != str(build)
        or root.get(ANDROID + "versionCodeMajor", "0") != "0"
        or root.get("split") is not None
        or len(root.findall("application")) != 1
    ):
        raise ValueError("Choose the standalone personal APK for this build.")
    app = root.find("application")
    if any(
        app.get(ANDROID + key, "false") != "false" for key in ("debuggable", "testOnly")
    ):
        raise ValueError(
            "Stable releases need an APK built without debug or test mode."
        )
    if app.get(ANDROID + "allowBackup") != "false":
        raise ValueError("Disable Android backup for the release build.")
    channels = [
        item.get(ANDROID + "value")
        for item in app.findall("meta-data")
        if item.get(ANDROID + "name") == "app.mellownext.release.channel"
    ]
    if channels != ["stable"]:
        raise ValueError("Build the APK with the stable update channel.")


def check_loads(abi, report):
    # Use LLVM for both uncompressed and compressed ELF files. APK entry
    # alignment alone does not establish 16 KB alignment of LOAD segments.
    address = rb"(0x[0-9a-fA-F]+)"
    load = rb"LOAD\s+off\s+" + address + rb"\s+vaddr\s+" + address
    load += rb"\s+paddr\s+0x[0-9a-fA-F]+\s+align\s+2\*\*(\d+)"
    objects = re.findall(rb"file format (\S+)", report)
    entries = [
        line.strip()
        for line in report.splitlines()
        if line.strip().startswith(b"LOAD ")
    ]
    if not entries or objects != [ARCHITECTURES[abi].encode()]:
        raise ValueError(f"Expected a shared library for {abi}.")
    for line in entries:
        fields = re.fullmatch(load, line)
        if (
            not fields
            or int(fields[3]) < 14
            or (int(fields[1], 16) - int(fields[2], 16)) % 16384
        ):
            raise ValueError("Rebuild this library for devices with 16 KB pages.")


def stable_libraries(archive, root):
    libraries = {abi: set() for abi in ARCHITECTURES}
    for item in archive.infolist():
        if not item.filename.startswith("lib/") or not item.filename.endswith(".so"):
            continue
        parts = item.filename.split("/")
        if (
            len(parts) != 3
            or parts[1] not in libraries
            or not 0 < item.file_size <= 512 * 1024**2
        ):
            raise ValueError(f"Unexpected Android library at {item.filename}.")
        _, abi, name = parts
        libraries[abi].add(name)
        data = archive.read(item)
        if name == "libmellow_android_update.so" and (not root or root not in data):
            raise ValueError(
                f"The {abi} updater needs the selected public release root."
            )
        report = subprocess.check_output(["llvm-objdump", "-p", "-"], input=data)
        try:
            check_loads(abi, report)
        except ValueError as error:
            raise ValueError(f"{item.filename} — {error}") from error
    for abi, names in libraries.items():
        missing = REQUIRED - names
        if missing:
            raise ValueError(f"Missing {abi} library {min(missing)}.")


def check_stable(apk, build, expected, root):
    if not expected:
        raise ValueError("Specify --android-cert-sha256 for a stable Android release.")
    verified = subprocess.check_output(
        ["apksigner", "verify", "--verbose", "--print-certs-pem", apk], text=True
    )
    require_certificate(verified, expected)
    stable_manifest(
        subprocess.check_output(["apkanalyzer", "manifest", "print", apk]), build
    )
    subprocess.run(["zipalign", "-c", "-P", "16", "4", apk], check=True)
    with zipfile.ZipFile(apk) as archive:
        stable_libraries(archive, root)
