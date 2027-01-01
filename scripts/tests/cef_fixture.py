"""Tiny stand-ins for the engines in a package."""

import hashlib
import io
import json
import sys
from pathlib import Path
from zipfile import ZipFile, ZipInfo

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import blocker_files


def windows(package):
    """The folder in a ZIP and the digests to pin for it."""
    names = package["chromium_files"]()
    files = {name: name.encode() for name in names}
    files["cef/mellowcef.dll"] = b"RunWinMain" + package["WEB"]
    digests = {
        name.removeprefix("cef/"): hashlib.sha256(body).hexdigest() for name, body in files.items()
    }
    language = "locales/en-US.pak"
    sdk = package["SDK"]
    pins = {name: digests[name] for name in package["CHROMIUM"] if name != sdk["LOCALES"]}
    pins[sdk["LOCALES"]] = sdk["locales_digest"]({language: digests[language]})
    return files, pins


def linux(package):
    """The desktop and the Chromium folder in a Linux package."""
    app = package["APP"]
    files = {name.removeprefix(app): b"x" for name in package["REQUIRED"]}
    for name, texts in package["PARTS"].items():
        files[name.removeprefix(app)] = b" ".join(texts)
    return files | blocker()


def blocker():
    """The real filter lists. Every package has the ones of this checkout."""
    return {name: path.read_bytes() for name, path in blocker_files.files().items()}


MANIFEST = {
    "browser_specific_settings": {"gecko": {"id": "blocker@mellownext.app"}},
    "hidden": True,
    "permissions": ["webRequest", "webRequestBlocking"],
}


def gecko_archive(program=b"\0asm", **changed):
    """The archive in the Gecko folder that holds its blocker."""
    data = io.BytesIO()
    with ZipFile(data, "w") as archive:
        for name, body in (
            ("manifest.json", json.dumps(MANIFEST | changed)), ("blocker.wasm", program),
        ):
            archive.writestr(ZipInfo("mellow-blocker/" + name), body)
    return data.getvalue()
