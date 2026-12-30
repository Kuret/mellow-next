"""Temporary release keys and a test-only loopback HTTPS mirror."""

import http.server
import ssl
import subprocess
import threading
from contextlib import contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def run(*command, env=None, ok=True):
    result = subprocess.run(
        [str(arg) for arg in command],
        capture_output=True,
        text=True,
        env=env,
        timeout=120,
        check=False,
    )
    if (result.returncode == 0) != ok:
        raise AssertionError(
            f"{result.args[0]} returned {result.returncode}\n{result.stdout}\n{result.stderr}"
        )
    return result.stdout.strip()


def signing_args(keys):
    return [arg for path in keys for arg in ("--key", path)]


class Authority:
    def __init__(self, base, previous=None, expiry="in 12 weeks"):
        base.mkdir(mode=0o700)
        self.root = base / "root.json"
        self.version = previous.version + 1 if previous else 1
        self.root_keys = []
        self.signers = []
        run("tuftool", "root", "init", self.root)
        run("tuftool", "root", "set-version", self.root, self.version)
        run("tuftool", "root", "expire", self.root, expiry)
        for role, threshold in (
            ("root", 2),
            ("targets", 2),
            ("snapshot", 1),
            ("timestamp", 1),
        ):
            run("tuftool", "root", "set-threshold", self.root, role, threshold)
            for i in range(threshold):
                key = base / f"{role}-{i}.der"
                run(
                    "openssl",
                    "genpkey",
                    "-algorithm",
                    "ED25519",
                    "-outform",
                    "DER",
                    "-out",
                    key,
                )
                run("tuftool", "root", "add-key", self.root, "--role", role, "-k", key)
                (self.root_keys if role == "root" else self.signers).append(key)
        run("tuftool", "root", "sign", self.root, *signing_args(self.root_keys))
        if previous:
            run(
                "tuftool",
                "root",
                "sign",
                self.root,
                "--cross-sign",
                previous.root,
                *signing_args(previous.root_keys),
            )

    def publish(
        self,
        verifier,
        out,
        packages,
        build,
        revision,
        previous=None,
        keys=None,
        ok=True,
        channel="preview",
    ):
        args = [
            ROOT / "scripts/update-repository.py",
            "--root",
            self.root,
            "--verifier",
            verifier,
            "--out",
            out,
            "--channel",
            channel,
            "--build",
            build,
            "--revision",
            revision,
            *signing_args(self.signers if keys is None else keys),
        ]
        if previous:
            args.extend(["--previous-metadata", previous / "metadata"])
        for path in packages:
            args.extend(["--package", path])
        run(*args, ok=ok)
        if ok and (
            not out.is_dir() or any(item.is_symlink() for item in out.rglob("*"))
        ):
            raise AssertionError("The test release must contain regular files.")
        return out


class Mirror(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        server = self.server
        server.requests.append((self.path, dict(self.headers)))
        parts = self.path.split("/")
        if (
            len(parts) != 4
            or parts[:2] != ["", "releases"]
            or parts[2] not in ("metadata", "targets")
            or not parts[3].replace("-", "").replace(".", "").isalnum()
        ):
            self.send_error(404)
            return
        path = server.repo / parts[2] / parts[3]
        if self.path == server.redirect:
            self.send_response(302)
            self.send_header("Location", "/releases/metadata/redirected.json")
            self.end_headers()
            return
        if not path.is_file() or path.is_symlink():
            self.send_error(404)
            return
        size = path.stat().st_size
        self.send_response(200)
        self.send_header("Content-Length", str(size))
        self.end_headers()
        with path.open("rb") as source:
            while chunk := source.read(128 * 1024):
                if parts[2] == "targets" and server.fault:
                    if server.fault == "pause":
                        self.wfile.write(chunk[: len(chunk) // 2])
                        server.started.set()
                        server.released.wait(timeout=20)
                        return
                    if server.fault == "interrupt":
                        self.wfile.write(chunk[: len(chunk) // 2])
                        return
                    chunk = bytes([chunk[0] ^ 1]) + chunk[1:]
                self.wfile.write(chunk)


@contextmanager
def mirror(directory, repo):
    """Trust this CA only in the short-lived test clients."""
    directory.mkdir(mode=0o700)
    ca, key = directory / "ca.crt", directory / "ca.key"
    leaf, request = directory / "server.key", directory / "server.csr"
    cert, ext = directory / "server.crt", directory / "server.ext"
    run(
        "openssl",
        "req",
        "-new",
        "-x509",
        "-newkey",
        "ec",
        "-pkeyopt",
        "ec_paramgen_curve:prime256v1",
        "-noenc",
        "-days",
        1,
        "-keyout",
        key,
        "-out",
        ca,
        "-subj",
        "/CN=Mellow temporary test root",
        "-addext",
        "basicConstraints=critical,CA:TRUE",
        "-addext",
        "keyUsage=critical,keyCertSign,cRLSign",
    )
    run(
        "openssl",
        "req",
        "-new",
        "-newkey",
        "ec",
        "-pkeyopt",
        "ec_paramgen_curve:prime256v1",
        "-noenc",
        "-keyout",
        leaf,
        "-out",
        request,
        "-subj",
        "/CN=localhost",
    )
    ext.write_text(
        "subjectAltName=IP:127.0.0.1\nbasicConstraints=critical,CA:FALSE\nextendedKeyUsage=serverAuth\n"
    )
    run(
        "openssl",
        "x509",
        "-req",
        "-in",
        request,
        "-CA",
        ca,
        "-CAkey",
        key,
        "-CAcreateserial",
        "-out",
        cert,
        "-days",
        1,
        "-extfile",
        ext,
    )
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_3
    ctx.load_cert_chain(cert, leaf)
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Mirror) as server:
        server.socket = ctx.wrap_socket(server.socket, server_side=True)
        server.url = f"https://127.0.0.1:{server.server_port}/releases/"
        server.cert_env = {
            "SSL_CERT_FILE": str(ca),
            "SSL_CERT_DIR": str(directory / "empty"),
        }
        server.repo = repo
        server.fault = None
        server.redirect = None
        server.requests = []
        server.started = threading.Event()
        server.released = threading.Event()
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            yield server
        finally:
            server.shutdown()
            worker.join()
