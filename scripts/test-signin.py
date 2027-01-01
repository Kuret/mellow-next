#!/usr/bin/env python3
"""Build a synthetic connector offline and run only in a disposable Linux namespace."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
GO = ROOT / "helpers/passwords"
FIXTURES = ROOT / "crates/probe/src/signin"
TOOLS = ROOT / "crates/host/tests/corpus/tools"
NAMES = "login.example.test sibling.example.test unrelated.test"


def fake_only(info):
    lines = info.splitlines()
    return (
        "\tpath\tmellow/passwords" in lines
        and any(s.startswith("\tmod\tmellow/passwords\t") for s in lines)
        and [s for s in lines if s.startswith("\tbuild\t-tags=")] == ["\tbuild\t-tags=fake"]
        and "\tbuild\tCGO_ENABLED=0" in lines
        and "1password" not in info.lower()
    )


def reject_unsafe_builds():
    fake = ("\tpath\tmellow/passwords\n\tmod\tmellow/passwords\t(devel)\n"
            "\tbuild\t-tags=fake\n\tbuild\tCGO_ENABLED=0\n")
    for invalid in ("", fake.replace("fake", "desktop"), fake.replace("fake", "fake,desktop"),
                    fake.replace("=0", "=1"), fake.replace("mellow/", "another/"),
                    fake + "\tdep\tgithub.com/1password/onepassword-sdk-go\tv0\n"):
        if fake_only(invalid):
            raise SystemExit("Unsafe connector accepted")
    if not fake_only(fake):
        raise SystemExit("Synthetic connector rejected")


def connector(root):
    # No path override, installed helper lookup, Go workspace, SDK or network fallback.
    goroot, modules = subprocess.check_output(
        ["go", "env", "GOROOT", "GOMODCACHE"], cwd=GO, text=True,
        env={**os.environ, "GOTOOLCHAIN": "local", "GOTELEMETRY": "off"}
    ).splitlines()
    env = dict(HOME=str(root), TMPDIR=str(root), PATH="/usr/bin:/bin", GOMODCACHE=modules,
               CGO_ENABLED="0", GOTOOLCHAIN="local", GOENV="off", GOWORK="off",
               GOPROXY="off", GOTELEMETRY="off", GOFLAGS="-mod=readonly -p=4 -tags=fake -trimpath")

    def go(*args):
        return subprocess.check_output([Path(goroot) / "bin/go", *args], env=env, cwd=GO, text=True)

    if "1password" in go("list", "-deps", "-test", "./...").lower():
        raise SystemExit("SDK in synthetic build")
    for name, args in (("fake", ["build"]), ("go-tests", ["test", "-c"])):
        binary = root / name
        go(*args, "-o", binary, ".")
        if not fake_only(go("version", "-m", binary)):
            raise SystemExit("Rejected synthetic build metadata")
        (root / (name + ".sha")).write_text(hashlib.sha256(binary.read_bytes()).hexdigest())


def rust_test(name, *selection):
    output = subprocess.check_output([
        "cargo", "test", "--offline", "--locked", "-j4", *selection, "--no-run", "--message-format=json",
    ], cwd=ROOT, env={**os.environ, "TMPDIR": "/var/tmp"}, text=True)
    (test,) = [row["executable"] for row in map(json.loads, output.splitlines())
               if row.get("executable") and row["target"]["name"] == name]
    return Path(test)


def sandbox(root, mode, engine, case):
    if not os.getuid():
        raise SystemExit("Unprivileged Linux user required")
    # Change the privileged-port cutoff only in a new network namespace.
    args = ["unshare", "--user", "--map-root-user", "--net", "sh", "-ec",
            'ip link set lo up; echo 0 >/proc/sys/net/ipv4/ip_unprivileged_port_start; exec "$@"',
            "signin", "bwrap", "--unshare-all", "--share-net", "--uid", str(os.getuid()),
            "--gid", str(os.getgid()), "--clearenv", "--die-with-parent", "--new-session",
            "--hostname", "signin", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp",
            "--tmpfs", "/run", "--dir", "/tmp/home", "--chdir", "/tmp",
            "--setenv", "HOME", "/tmp/home", "--setenv", "LANG", "C.UTF-8",
            "--setenv", "PATH", "/usr/bin:/bin"]

    def mount(path, dest):
        args.extend(["--ro-bind", path, dest])

    for path in ("/usr/lib", "/usr/share", "/etc/fonts", "/etc/ssl/openssl.cnf"):
        if engine == "webkit" and path.startswith("/usr/") and "MELLOW_WEBKIT_SYSROOT" in os.environ:
            layer = Path(os.environ["MELLOW_WEBKIT_SYSROOT"]) / path.lstrip("/")
            args.extend(["--overlay-src", path, "--overlay-src", layer, "--ro-overlay", path])
        else:
            mount(path, path)
    if engine == "webkit":
        for name in ("block", "bus", "class", "dev", "devices"):
            args.extend(["--dir", "/sys/" + name])
        for tool in ("bwrap", "xdg-dbus-proxy"):
            mount("/usr/bin/" + tool, "/usr/bin/" + tool)
        args.extend(["--dir", "/etc/ca-certificates/trust-source/anchors",
                     "--dir", "/etc/ssl/certs"])
    for path in map(Path, ("/bin", "/lib", "/lib64")):
        if path.is_symlink():
            args.extend(["--symlink", path.readlink(), path])
        elif path.exists() and path.name != "bin":
            mount(path, path)
    for tool in ("python3", "openssl", "certutil", "bash", "env", "cp", "mkdir", "dirname"):
        mount("/usr/bin/" + tool, "/usr/bin/" + tool)
    for name, data in {"hosts": f"127.0.0.1 localhost {NAMES}\n",
                       "nsswitch.conf": "hosts: files\n"}.items():
        (root / name).write_text(data)
        mount(root / name, "/etc/" + name)
    mount(FIXTURES, "/fixtures")
    if mode in ("connector", "timing", "forms"):
        connector(root)
        for name in ("fake", "go-tests", "fake.sha", "go-tests.sha"):
            mount(root / name, "/" + name)
        if (GO / "testdata").exists():
            mount(GO / "testdata", "/tmp/testdata")
    if mode in ("connector", "timing"):
        mount(rust_test("mellow_passwords", "-p", "mellow-passwords", "--features",
                        "desktop", "--lib"), "/worker")
    if mode in ("tls", "forms", "manual"):
        if engine == "webkit":
            env, binary = "MELLOW_WEBKIT", "/webkit/mellow-webkit"
            webkit = Path(os.environ[env]).resolve(strict=True)
            if webkit.name != "mellow-webkit":
                raise SystemExit("Expected mellow-webkit")
            mount(webkit, binary)
        elif engine == "gecko":
            env, binary = "MELLOW_GECKO", "/gecko/firefox"
            gecko = Path(os.environ[env]).resolve(strict=True)
            if gecko.name != "firefox" or not (gecko.parent / "omni.ja").is_file():
                raise SystemExit("Expected staged Gecko helper")
            mount(gecko.parent, "/kit/gecko")
        else:
            env, binary = "MELLOW_CEF_OSR", "/cef/mellowcef"
            cef = Path(os.environ["MELLOW_CEF_OSR"]).resolve(strict=True)
            if cef.name != "mellowcef":
                raise SystemExit("Expected mellowcef")
            for file in ("mellowcef", "chrome-sandbox", "libcef.so", "chrome_100_percent.pak",
                         "chrome_200_percent.pak", "resources.pak", "locales", "icudtl.dat",
                         "v8_context_snapshot.bin", "libvk_swiftshader.so", "libvulkan.so.1",
                         "vk_swiftshader_icd.json"):
                if (cef.parent / file).exists():
                    mount((cef.parent / file).resolve(), "/kit/cef/" + file)
        if engine != "webkit":
            wrapper = root / "trusted"
            wrapper.write_text((TOOLS / "trusting-helper.sh").read_text().replace(
                "@nss", "/tmp/nss").replace("@helper", "/kit" + binary))
            wrapper.chmod(0o700)
            mount(wrapper, binary)
        mount(ROOT / "resources", "/blocking")
        args.extend(["--setenv", env, binary])
        if mode == "manual":
            mount(rust_test("web", "-p", "mellow-host", "--test", "web"), "/web")
        else:
            mount(rust_test("signin", "-p", "mellow-host", "--test", "signin"), "/signin")
    args.extend(["/usr/bin/python3", "-I", "-B", "/fixtures/run.py", mode])
    if case:
        if mode != "forms" or not re.fullmatch(r"[a-z0-9_]+", case):
            raise SystemExit("Expected an adapter test name")
        args.append(case)
    result = subprocess.run(args, stdin=subprocess.DEVNULL, capture_output=True, timeout=540)
    # Only emit test names and counts. Keep raw helper logs private even on failure.
    for canary in ("fixture-user", "fixture-password", "fixture-seed",
                   "saved-user-canary", "saved-secret-canary", "saved-title-canary"):
        if any(canary.encode(encoding) in stream
               for encoding in ("utf-8", "utf-16le") for stream in (result.stdout, result.stderr)):
            raise SystemExit("Synthetic value in output")
    output = result.stdout.decode(errors="replace")
    for line in output.splitlines():
        if re.fullmatch(r"test [a-z0-9_:]+ \.\.\. (ok|FAILED)|test result: ok\. [0-9]+ passed;.*"
                        r"|timing (early|late) n=20 first_ms=\d+ open_ms=\d+ names_ms=\d+ get_ms=\d+"
                        r"|signin (guard|connector) passed|Error: private value in ordinary event", line):
            print(line)
    if result.returncode:
        raise SystemExit("Sign-in isolation or test failed")
    if mode in ("manual", "forms", "tls") and not re.search(
            r"^test result: ok\. [1-9]\d* passed;", output, re.M):
        raise SystemExit("No successful browser tests")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("guard", "connector", "timing", "tls", "cef", "manual", "gecko", "gecko-manual", "gecko-tls", "webkit-tls", "webkit"))
    parser.add_argument("--case")
    options = parser.parse_args()
    reject_unsafe_builds()
    with tempfile.TemporaryDirectory(dir="/var/tmp", prefix="signin-") as work:
        engine = options.mode.split("-")[0] if options.mode.startswith(("gecko", "webkit")) else "cef"
        mode = options.mode.removeprefix(engine + "-")
        sandbox(Path(work), "forms" if mode == engine else mode, engine, options.case)
