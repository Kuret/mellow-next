#!/usr/bin/env python3
"""Exercise TUF signing, root rotation and release downloads with fresh local keys."""

import argparse
import hashlib
import io
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

from release_android import version_code

sys.path.insert(0, str(Path(__file__).parent / "tests"))
from release_fixture import ROOT, Authority, mirror, run, signing_args

PRODUCTS = json.loads((ROOT / "crates/update/products.json").read_text())


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def package(directory, marker):
    directory.mkdir()
    path = directory / PRODUCTS["relay-linux-x64"]
    with tarfile.open(path, "w:gz") as archive:
        for name in (
            "mellow-sync",
            "mellow-rescue",
            "mellow-relay",
            "mellow-relay-update",
            "PERSONAL-SYNC.md",
        ):
            info = tarfile.TarInfo(f"Mellow-Next-Relay/{name}")
            info.mode = 0o600 if name.endswith(".md") else 0o700
            data = (name + marker).encode()
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))
    return path


def exercise(work, verifier, real, ladybird=False):
    v1 = Authority(work / "old")
    v2 = Authority(work / "new", previous=v1)
    first = package(work / "build1", "initial")
    second = package(work / "build2", "revised")
    v1.publish(
        verifier, work / "incomplete", [first], 1, 1, keys=v1.signers[1:], ok=False
    )
    assert not (work / "incomplete").exists()
    one = v1.publish(verifier, work / "first", [first], 1, 1)
    two = v1.publish(verifier, work / "second", [second], 2, 2)
    replacement = v1.publish(verifier, work / "replaced", [first], 2, 3)
    latest = v2.publish(verifier, work / "rotated", [second], 3, 4, previous=two)
    print(
        "Both signing keys are required. The new root verifies from the original trust anchor."
    )

    out = work / "downloads"
    out.mkdir()
    with mirror(work / "tls", one) as server:

        def check(
            action=(),
            *,
            product="relay-linux-x64",
            installed=0,
            root=v1.root,
            channel="preview",
            state="cache",
            offline=False,
            tls=True,
            ok=True,
        ):
            source = ("--repository", server.repo) if offline else ("--url", server.url)
            return run(
                verifier,
                "--root",
                root,
                *source,
                "--product",
                product,
                "--installed",
                installed,
                "--state",
                work / state,
                "--channel",
                channel,
                *(action or ("check",)),
                env={**os.environ, **(server.cert_env if tls else {})},
                ok=ok,
            )

        def download(data, **options):
            return check(
                (
                    "download",
                    "--build",
                    data["build"],
                    "--sha256",
                    data["sha256"],
                    "--out",
                    out,
                ),
                **options,
            )

        check(ok=False, tls=False)
        assert not server.requests
        info = json.loads(check())
        assert info["sha256"] == sha256(first)
        assert not any("/targets/" in path for path, _ in server.requests)
        assert json.loads(check(installed=1)) is None
        check(ok=False, installed=2)
        check(ok=False, channel="stable")
        check(ok=False, product="windows-x64")
        check(ok=False, state="different", root=v2.root)
        expired = work / "expired.json"
        shutil.copyfile(v1.root, expired)
        run("tuftool", "root", "expire", expired, "2001-01-01T00:00:00Z")
        run("tuftool", "root", "sign", expired, *signing_args(v1.root_keys))
        check(ok=False, state="expired", root=expired)
        for route in ("2.root.json", "timestamp.json"):
            server.redirect = f"/releases/metadata/{route}"
            check(ok=False)
            assert all("redirected" not in path for path, _ in server.requests)
        server.redirect = None
        assert json.loads(check(offline=True)) == info
        print(
            "Metadata checks did not download a package. Expired trust, untrusted TLS, redirects and wrong channels were rejected."
        )

        server.repo = two
        download(info, ok=False)
        current = json.loads(check(installed=1))
        assert current["sha256"] == sha256(second)
        for fault in ("interrupt", "modify"):
            server.fault = fault
            download(current, ok=False)
            assert not list(out.iterdir())
        server.fault = None
        saved = Path(download(current, installed=1))
        assert sha256(saved) == sha256(second)
        download(current, ok=False)
        assert list(out.iterdir()) == [saved] and sha256(saved) == sha256(second)
        print(
            "A changed release needed new approval. Incomplete files and modified bytes never reached Downloads."
        )

        server.repo = one
        check(ok=False)
        server.repo = replacement
        check(ok=False)
        server.repo = latest
        rotated = json.loads(check(installed=2))
        assert rotated["build"] == 3
        assert sha256(Path(download(rotated, installed=2))) == sha256(second)
        assert json.loads(check(root=v2.root)) == rotated
        print(
            "The client refused a rollback and a reassigned build. A fresh set of keys delivered the next release."
        )

        changed = work / "changed"
        shutil.copytree(latest, changed)
        server.repo = changed
        timestamp = changed / "metadata/timestamp.json"
        value = json.loads(timestamp.read_bytes())
        value["signed"]["version"] += 1
        timestamp.write_text(json.dumps(value))
        check(ok=False, state="altered")
        server.repo = latest
        for path, headers in server.requests:
            assert path.startswith("/releases/") and "?" not in path
            assert not {"authorization", "referer", "cookie"}.intersection(
                key.lower() for key in headers
            )
        print(
            "A modified timestamp failed verification. No cookies, credentials or referrers went to the mirror."
        )

        if real:
            # Actual APKs already have a fixed version. Their build numbers
            # belong in an independent channel, outside the rollback tests.
            authority = Authority(work / "packages")
            apk = next((p for p in real if p.name == PRODUCTS["android"]), None)
            version = version_code(apk) if apk is not None else 1
            if apk is not None:
                authority.publish(
                    verifier, work / "wrong-version", [apk], version + 1, 1, ok=False
                )
                assert not (work / "wrong-version").exists()
            server.repo = authority.publish(verifier, work / "actual", real, version, 1)
            trust = {"root": authority.root, "state": "personal"}
            for path in real:
                product = next(k for k, v in PRODUCTS.items() if v == path.name)
                details = json.loads(check(product=product, **trust))
                assert details["build"] == version
                verified = Path(download(details, product=product, **trust))
                assert sha256(path) == sha256(verified) == details["sha256"]
                print(
                    f"{product} passed the signed HTTPS round trip ({details['bytes']} bytes)."
                )

                if ladybird:
                    subprocess.run(
                        ["bash", ROOT / "scripts/tests/ladybird-upgrade.sh", verified],
                        check=True,
                        timeout=420,
                    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--verifier", type=Path, default=ROOT / "target/release/mellow-update"
    )
    parser.add_argument(
        "--package",
        type=Path,
        action="append",
        default=[],
        help="Also round-trip this unpaired package.",
    )
    parser.add_argument(
        "--ladybird-upgrade",
        action="store_true",
        help="Test an upgrade from the previous Ladybird build to the verified lab.",
    )
    args = parser.parse_args()
    if args.ladybird_upgrade and [path.name for path in args.package] != [
        PRODUCTS["ladybird-linux-x64"]
    ]:
        parser.error("Pass --ladybird-upgrade with only the offline Ladybird package.")
    if not __debug__:
        parser.error("Enable Python assertions for this test.")
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="mellow-release-") as directory:
        exercise(
            Path(directory),
            args.verifier.resolve(strict=True),
            args.package,
            args.ladybird_upgrade,
        )


if __name__ == "__main__":
    main()
