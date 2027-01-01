"""A tiny stand-in for the patched Chromium folder in a Windows ZIP."""

import hashlib

EXTENSION = {"manifest.json": b"{}", "web_accessible_resources/empty": b""}
DESKTOP = b" mellow-chromium/bundled-ubo/1 "


def tree(extension=None):
    digest = hashlib.sha256()
    for name, body in sorted((extension or EXTENSION).items()):
        digest.update(name.encode() + b"\0" + hashlib.sha256(body).digest())
    return digest.hexdigest()


def files(windows):
    ubo = windows["UBO"]
    result = {name: b"file" for name in ubo["required_files"](windows["RUNTIME"])}
    exports = b" ".join(ubo["EXPORTS"])
    result[ubo["PREFIX"] + "libcef.dll"] = exports
    result[ubo["PREFIX"] + "mellowcef.dll"] = b"RunWinMain" + windows["WEB"] + exports
    result.update({ubo["ADDON"] + name: body for name, body in EXTENSION.items()})
    return result


def linux(windows):
    """The three parts of a Linux package that have to come from one build."""
    exports = b" ".join(windows["UBO"]["EXPORTS"])
    return {
        "mellow-desktop": windows["WEB"] + DESKTOP,
        "cef-ubo/mellowcef": windows["WEB"] + exports,
        "cef-ubo/libcef.so": exports,
    }
