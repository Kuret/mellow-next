"""Build the offline upgrade fixture without touching the shipping Gecko build."""

import importlib.util
import os
import shutil
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PRIOR = ROOT / "target/upgrade-fixture/gecko-162.0.1"
PINS = {
    "source.tar.xz": (
        "source/firefox-162.0.1.source.tar.xz",
        "1346b00738c3e6ec2fc21203b1b82df9855b1642923cc05ac840d3af3d5301aba6ea44e1f85fd3bb21d6bfebe723a84415e748b93a993b4302820ec2b4ab5f1a",
    ),
    "firefox.tar.xz": (
        "linux-x86_64/en-US/firefox-162.0.1.tar.xz",
        "9886154c6c3cda41814f36f32f4009447101fb8440e4ce528b142aee4f72797d958cf24025a6e13fb3c1cee2196ec2680057aeab2e2dcbc3406a7ed8336e987c",
    ),
}


def helper():
    # Keep old binaries and sources out of the normal packaging paths.
    spec = importlib.util.spec_from_file_location(
        "prior_gecko_builder", ROOT / "helpers/gecko/build.py"
    )
    builder = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(builder)
    builder.OUT = PRIOR
    builder.CACHE = PRIOR / "archives"
    builder.SOURCE = PRIOR / "src"
    builder.BUILD_ID = "20261214154921"
    builder.VERSION = "162.0.1"
    for name, (path, sha) in PINS.items():
        builder.FILES[name] = (
            f"https://archive.mozilla.org/pub/firefox/releases/162.0.1/{path}",
            sha,
        )
    return builder


def copy_for_test(path):
    worker = helper()
    worker.copy_package("linux", PRIOR / "linux/dist/firefox", path)


def main():
    os.umask(0o077)
    worker = helper()
    worker.CACHE.mkdir(parents=True, exist_ok=True)
    addon = ROOT / "target/gecko-build/archives/ublock.xpi"
    if addon.is_file() and not (worker.CACHE / addon.name).exists():
        shutil.copyfile(addon, worker.CACHE / addon.name)
    worker.prepare_source()
    worker.install_modules()
    worker.build("linux", refresh=True)


if __name__ == "__main__":
    main()
