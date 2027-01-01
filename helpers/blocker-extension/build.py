"""Stage the same pinned extension for GeckoView or desktop Gecko."""

import argparse
import hashlib
import json
import subprocess
from pathlib import Path

HERE = Path(__file__).resolve().parent
WASM = HERE / "target/wasm32-unknown-unknown/release/mellow_gecko_blocker.wasm"
LIBRARY = HERE.parents[1] / "resources/ublock/library.json"


# Only these reviewed sources may be included in the privileged built-in.
SOURCES = (
    "api.js",
    "background.mjs",
    "blank.js",
    "documents.mjs",
    "engine.mjs",
    "filter.mjs",
    "manifest.json",
    "names.js",
    "once.mjs",
    "schema.json",
    "transfer.mjs",
)


def assets(android=False):
    subprocess.run(
        [
            "cargo",
            "build",
            "--locked",
            "--release",
            "-j",
            "4",
            "--lib",
            "--target",
            "wasm32-unknown-unknown",
            "--target-dir",
            HERE / "target",
        ],
        cwd=HERE,
        check=True,
    )
    files = {name: (HERE / "extension" / name).read_bytes() for name in SOURCES}
    files["blocker.wasm"] = WASM.read_bytes()
    manifest = json.loads(files["manifest.json"])
    if android:
        manifest["permissions"].extend(
            ["geckoViewAddons", "nativeMessaging", "unlimitedStorage"]
        )
        files["library.json"] = LIBRARY.read_bytes()
    # Both built-in installers compare versions before replacing a cached manifest.
    digest = hashlib.sha256(b"".join(files.values())).digest()
    manifest["version"] = "1." + ".".join(
        str(int.from_bytes(digest[i : i + 2], "big")) for i in (0, 2, 4)
    )
    files["manifest.json"] = json.dumps(manifest, indent=2).encode()
    return files


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--android", type=Path, required=True)
    args = cli.parse_args()
    args.android.mkdir(exist_ok=True, parents=True)
    for name, data in assets(android=True).items():
        (args.android / name).write_bytes(data)
