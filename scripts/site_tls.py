"""Check certificate handling on the disposable HTTPS profile test site."""

import ssl
from contextlib import ExitStack, contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Event, Thread


def identity(folder, name="site"):
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(Path(folder) / f"{name}.crt", Path(folder) / f"{name}.key")
    return ctx


class Check(BaseHTTPRequestHandler):
    def do_GET(self):
        self.server.requested.set()
        self.send_response(204)
        self.end_headers()

    def log_message(self, *_):
        pass


class Origin(ThreadingHTTPServer):
    def __init__(self, directory, name):
        self.context = identity(directory, name)
        self.contacted = Event()
        self.requested = Event()
        super().__init__(("127.0.0.1", 0), Check)

    def finish_request(self, connection, address):
        self.contacted.set()
        connection.settimeout(4)
        try:
            with self.context.wrap_socket(connection, server_side=True) as secure:
                super().finish_request(secure, address)
        except (ssl.SSLError, ConnectionError, TimeoutError):
            # Rejecting either negative control can close the connection here.
            pass

    @property
    def url(self):
        return f"https://127.0.0.1:{self.server_port}"


@contextmanager
def checks(directory):
    if not directory:
        yield []
        return
    with ExitStack() as stack:
        servers = []
        for name in ("site", "mismatch", "untrusted"):
            server = stack.enter_context(Origin(directory, name))
            thread = Thread(target=server.serve_forever, args=(0.05,))
            thread.start()
            stack.callback(thread.join)
            stack.callback(server.shutdown)
            servers.append(server)
        yield [s.url for s in servers]
        assert all(s.contacted.is_set() for s in servers)
        assert [s.requested.is_set() for s in servers] == [True, False, False]
        print("Only the trusted HTTPS origin received an HTTP request.")
