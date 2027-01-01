"""Private test namespace. No arguments for paths, network destinations or helper selection."""

import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import resource
import socket
import ssl
import subprocess
import sys
import threading
import urllib.error
import urllib.request

HOSTS = {443: ("login.example.test",), 8443: ("sibling.example.test", "unrelated.test")}


def check(condition):
    if not condition:
        raise RuntimeError("Isolation failure")


def certificates():
    key = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-noenc"]
    for name in ("root", "site"):
        args = ["-x509", "-days", "1", "-addext", "basicConstraints=critical,CA:TRUE,pathlen:0",
                "-addext", "keyUsage=critical,keyCertSign,cRLSign"] if name == "root" else ["-new"]
        subprocess.run(["openssl", "req", *args, *key, "-subj", "/CN=" + name, "-keyout",
                        name + ".key", "-out", "root.crt" if name == "root" else "site.csr"], check=True)
    names = ",".join("DNS:" + host for hosts in HOSTS.values() for host in hosts)
    Path("ext").write_text(f"subjectAltName={names}\nbasicConstraints=critical,CA:FALSE\n"
                           "keyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\n")
    subprocess.run(["openssl", "x509", "-req", "-in", "site.csr", "-extfile", "ext", "-days", "1",
                    "-CA", "root.crt", "-CAkey", "root.key", "-out", "site.crt"], check=True)
    Path("root.key").unlink()
    Path("nss").mkdir()
    subprocess.run(["certutil", "-N", "-d", "sql:nss", "--empty-password"], check=True)
    subprocess.run(["certutil", "-A", "-d", "sql:nss", "-t", "C,,", "-n", "test",
                    "-i", "root.crt"], check=True)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain("site.crt", "site.key")
    Path("site.key").unlink()
    return context


class Site(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        if (self.path != "/challenge" or self.headers.get("Host") != "login.example.test"
                or self.headers.get("Content-Length", "0") != "0"):
            self.send_error(400)
            return
        self.send_response(303)
        self.send_header("Location", "/signin#otp")
        self.end_headers()

    def do_GET(self):
        port = self.server.server_port
        if self.headers.get("Host") not in [
            name if port == 443 else f"{name}:{port}" for name in HOSTS[port]
        ] or self.path != "/signin":
            self.send_response(404)
            self.end_headers()
            return
        body = Path("/fixtures/form.html").read_bytes()
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class Server(ThreadingHTTPServer):
    def finish_request(self, connection, address):
        connection.settimeout(4)
        try:
            with tls.wrap_socket(connection, server_side=True) as secure:
                super().finish_request(secure, address)
        except (ssl.SSLError, ConnectionError, TimeoutError):
            pass


if __name__ == "__main__":
    check(Path(__file__) == Path("/fixtures/run.py") and os.getuid() != 0
          and os.uname().nodename == "signin" and Path.cwd() == Path("/tmp")
          and socket.if_nameindex() == [(1, "lo")] and not list(Path("/run").iterdir())
          and os.environ["HOME"] == "/tmp/home" and not list(Path("/tmp/home").iterdir()))
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    os.umask(0o077)
    tls = certificates()
    if "MELLOW_WEBKIT" in os.environ:
        for path in ("/etc/ca-certificates/trust-source/anchors/signin.crt",
                     "/etc/ssl/certs/ca-certificates.crt"):
            Path(path).write_bytes(Path("root.crt").read_bytes())
    for port, hosts in HOSTS.items():
        server = Server(("127.0.0.1", port), Site)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        for host in hosts:
            origin = host if port == 443 else f"{host}:{port}"
            url = f"https://{origin}/signin"
            try:
                urllib.request.urlopen(url, timeout=5, context=ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT))
            except urllib.error.URLError as error:
                check(isinstance(error.reason, ssl.SSLCertVerificationError))
            else:
                raise RuntimeError("Untrusted test root accepted")
            with urllib.request.urlopen(url, timeout=5,
                                        context=ssl.create_default_context(cafile="root.crt")) as reply:
                check(reply.status == 200 and reply.read() == Path("/fixtures/form.html").read_bytes())
    print("signin guard passed", flush=True)
    if sys.argv[1] in ("connector", "timing", "forms"):
        for name in ("/fake", "/go-tests"):
            check(hashlib.sha256(Path(name).read_bytes()).hexdigest() == Path(name + ".sha").read_text())
        check(subprocess.check_output(["/fake", "--version"], timeout=5).strip() ==
              b"mellow-passwords-fake 1 MellowNext-Passwords-v1")
        subprocess.run(["/go-tests", "-test.timeout=60s", "-test.parallel=4"], check=True)
        if sys.argv[1] == "timing":
            worker = subprocess.run(
                ["/worker", "--ignored", "--exact", "--nocapture", "worker::tests::timed_vaults"],
                stdout=subprocess.PIPE, timeout=360)
            sys.stdout.buffer.write(worker.stdout)
            check(worker.returncode == 0 and b"test result: ok. 1 passed;" in worker.stdout)
        if sys.argv[1] == "connector":
            worker = subprocess.run(
                ["/worker", "--ignored", "--test-threads=1", "worker::tests::isolated_worker"],
                stdout=subprocess.PIPE, timeout=90)
            sys.stdout.buffer.write(worker.stdout)
            check(worker.returncode == 0 and b"test result: ok. 2 passed;" in worker.stdout)
        print("signin connector passed", flush=True)
    if sys.argv[1] == "manual":
        subprocess.run(["/web", "--ignored", "--test-threads=1", "sign_in::gecko_" if "MELLOW_GECKO" in os.environ else "sign_in::browser_"], check=True)
    if sys.argv[1] == "tls":
        subprocess.run(["/signin", "--ignored", "--exact", "fixture_tls"], check=True)
    if sys.argv[1] == "forms":
        only = ["--exact", "adapter::" + sys.argv[2]] if len(sys.argv) > 2 else []
        subprocess.run(["/signin", "--ignored", "--test-threads=1", *only], check=True)
