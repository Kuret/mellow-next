"""A disposable certificate authority and loopback RFC 3161 server for release tests."""

import hashlib
import http.server
import ssl
import subprocess
import threading
from contextlib import contextmanager

from release_fixture import run


class WindowsAuthority:
    def __init__(self, base):
        base.mkdir(mode=0o700)
        self.ca = base / "ca.pem"
        self.key = base / "ca.key"
        self.base = base
        self.request = base / "request.tsq"
        self.config = base / "tsa.conf"
        run(
            "openssl",
            "req",
            "-x509",
            "-newkey",
            "rsa:3072",
            "-nodes",
            "-days",
            2,
            "-subj",
            "/CN=Mellow temporary test root",
            "-addext",
            "basicConstraints=critical,CA:TRUE",
            "-addext",
            "keyUsage=critical,keyCertSign,cRLSign",
            "-keyout",
            self.key,
            "-out",
            self.ca,
        )
        self.pin = self.leaf("publisher", "codeSigning")
        self.leaf("timestamp", "critical,timeStamping")
        (base / "serial").write_text("01\n")
        self.config.write_text(
            """[tsa]
default_tsa=local
[local]
serial=serial
crypto_device=builtin
signer_cert=timestamp.pem
certs=ca.pem
signer_key=timestamp.key
signer_digest=sha256
default_policy=1.2.3.4.1
digests=sha256
accuracy=secs:1
ordering=no
tsa_name=yes
ess_cert_id_chain=no
ess_cert_id_alg=sha256
"""
        )

    def leaf(self, label, usage):
        path = self.base / label
        pem = path.with_suffix(".pem")
        csr = path.with_suffix(".csr")
        ext = path.with_suffix(".ext")
        ext.write_text(
            "basicConstraints=critical,CA:FALSE\n"
            "keyUsage=critical,digitalSignature\n"
            f"extendedKeyUsage={usage}\n"
        )
        run(
            "openssl",
            "req",
            "-new",
            "-newkey",
            "rsa:3072",
            "-nodes",
            "-subj",
            f"/CN=Mellow test {label}",
            "-keyout",
            path.with_suffix(".key"),
            "-out",
            csr,
        )
        run(
            "openssl",
            "x509",
            "-req",
            "-in",
            csr,
            "-days",
            1,
            "-CA",
            self.ca,
            "-CAkey",
            self.key,
            "-extfile",
            ext,
            "-out",
            pem,
        )
        return hashlib.sha256(ssl.PEM_cert_to_DER_cert(pem.read_text())).hexdigest()

    @contextmanager
    def timestamps(self):
        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(handler, *args):
                pass

            def do_POST(handler):
                handler.connection.settimeout(10)
                length = handler.headers.get("Content-Length", "")
                if (
                    handler.path != "/time"
                    or handler.headers.get_content_type()
                    != "application/timestamp-query"
                    or not length.isdecimal()
                    or not 1 <= int(length) <= 65536
                ):
                    handler.send_error(400)
                    return
                self.request.write_bytes(handler.rfile.read(int(length)))
                reply = subprocess.check_output(
                    [
                        "openssl",
                        "ts",
                        "-reply",
                        "-config",
                        self.config,
                        "-queryfile",
                        self.request,
                    ],
                    cwd=self.base,
                    timeout=10,
                    stderr=subprocess.PIPE,
                )
                handler.send_response(200)
                handler.send_header("Content-Type", "application/timestamp-reply")
                handler.send_header("Content-Length", str(len(reply)))
                handler.end_headers()
                handler.wfile.write(reply)

        with http.server.HTTPServer(("127.0.0.1", 0), Handler) as server:
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                yield f"http://127.0.0.1:{server.server_port}/time"
            finally:
                server.shutdown()
                thread.join()

    def sign(self, source, output, tsa=None, label="publisher"):
        run(
            "osslsigncode",
            "sign",
            "-certs",
            self.base / f"{label}.pem",
            "-key",
            self.base / f"{label}.key",
            "-h",
            "sha256",
            *(["-ts", tsa] if tsa else []),
            "-in",
            source,
            "-out",
            output,
        )
