"""Static site for an offline comparison. Only the in-memory ZIP crosses into the lab."""

import argparse
import contextlib
import http.server
import json
import os
import re
import selectors
import signal
import stat
import subprocess as sp
import sys
import tempfile
import threading
import time
from pathlib import Path
from urllib.parse import unquote
from zipfile import ZipFile

ENGINES = ("Ladybird", "Chromium", "Gecko", "WebKit")
TYPES = {
    "html": "text/html",
    "css": "text/css",
    "js": "text/javascript",
    "mjs": "text/javascript",
    "wasm": "application/wasm",
    "json": "application/json",
    "webmanifest": "application/manifest+json",
    "svg": "image/svg+xml",
    "ico": "image/x-icon",
    "png": "image/png",
    "jpg": "image/jpeg",
    "jpeg": "image/jpeg",
    "webp": "image/webp",
    "gif": "image/gif",
    "avif": "image/avif",
    "woff": "font/woff",
    "woff2": "font/woff2",
    "ttf": "font/ttf",
    "otf": "font/otf",
}
LIMIT = 16 * 1024 * 1024
RESPONSE_LIMIT = 1024 * 1024
RESPONSES = ".mellow-responses"
POLICY = (
    "default-src 'self'; script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval'; "
    "style-src 'self' 'unsafe-inline'; img-src 'self' blob: data:; font-src 'self' data:; "
    "object-src 'none'; frame-src 'none'; frame-ancestors 'none'; form-action 'none'; "
    "base-uri 'self'; worker-src 'self' blob:"
)


def mime(name):
    return TYPES.get(Path(name).suffix[1:].lower())


def snapshot(site, stream, responses=None):
    """Never bind a source directory into the browser or extract files by name."""
    if site.is_symlink() or not site.is_dir():
        raise ValueError("Choose a directory of built static files.")
    total = count = 0

    def fail(error):
        raise error

    with ZipFile(stream, "w") as archive:
        for folder, dirs, files, parent in os.fwalk(site, onerror=fail):
            prefix = Path(folder).relative_to(site)
            if len(prefix.parts) > 16:
                raise ValueError("The site has more than 16 levels of folders.")
            for name in dirs + files:
                count += 1
                if count > 2048:
                    raise ValueError("The site has more than 2,048 files and folders.")
                if name.startswith(".") or "\\" in name or not name.isprintable():
                    raise ValueError(
                        "Remove hidden files and unusual file names from the test site."
                    )
                info = os.stat(name, dir_fd=parent, follow_symlinks=False)
                if stat.S_ISDIR(info.st_mode):
                    continue
                if (
                    not stat.S_ISREG(info.st_mode)
                    or info.st_nlink != 1
                    or not mime(name)
                ):
                    raise ValueError(
                        f"Unsupported file or link in the test site: {prefix / name}"
                    )
                with open_at(parent, name) as item:
                    actual = os.fstat(item.fileno())
                    if not os.path.samestat(info, actual) or actual.st_nlink != 1:
                        raise ValueError(
                            "A file changed while Mellow copied it. Try again."
                        )
                    data = item.read(LIMIT + 1)
                    total += len(data)
                    if len(data) > LIMIT or total > 4 * LIMIT:
                        raise ValueError(
                            "Use files up to 16 MiB and a site up to 64 MiB."
                        )
                    archive.writestr(str(prefix / name), data)
        if "index.html" not in archive.namelist():
            raise ValueError("The site needs an index.html file at the top level.")
        if responses is not None:
            data = read_responses(responses, site)
            parse_responses(data, set(archive.namelist()))
            archive.writestr(RESPONSES, data)
    stream.seek(0)


def open_at(parent, name):
    flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_NOCTTY
    return os.fdopen(os.open(name, flags, dir_fd=parent), "rb")


def resource(path, items, app_route):
    # The first document uses a fixed URL for the lab handshake. Resolve
    # both root-relative and document-relative assets in the archive.
    try:
        path = unquote(path.partition("?")[0], errors="strict")
    except UnicodeError:
        return None
    if not path.startswith("/") or "\\" in path or not path.isprintable():
        return None
    if path == "/case/compare":
        return "index.html"
    key = path.removeprefix("/")
    if key.endswith("/") or not key:
        key += "index.html"
    if any(not part or part.startswith(".") for part in key.split("/")):
        return None
    for name in (key, key.removeprefix("case/")):
        if name in items and mime(name):
            return name
    # A missing script, image or API response must never become HTML.
    if app_route and "." not in path.rstrip("/").rsplit("/", 1)[-1]:
        return "index.html"
    return None


def read_responses(path, site):
    info = path.lstat()
    if (
        path.suffix.lower() != ".json"
        or not stat.S_ISREG(info.st_mode)
        or info.st_nlink != 1
        or path.resolve().is_relative_to(site.resolve())
    ):
        raise ValueError(
            "Choose a JSON file outside the site directory. Do not use a link or a special file."
        )
    with open_at(None, path) as source:
        actual = os.fstat(source.fileno())
        if not os.path.samestat(info, actual) or actual.st_nlink != 1:
            raise ValueError("The responses file changed. Try again.")
        return source.read(RESPONSE_LIMIT + 1)


def unique_object(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("Duplicate key")
    return result


def valid_target(target, items):
    path, separator, query = target.partition("?")
    if separator and not query:
        return False
    if not re.fullmatch(r"/[A-Za-z0-9._~!$&'()*+,;=:@%/?-]{1,2047}", target):
        return False
    if re.search(r"%(?![0-9a-fA-F]{2})", target) or re.search(
        r"%(?:2f|3f|23)", path, re.IGNORECASE
    ):
        return False
    try:
        decoded = unquote(target, errors="strict")
    except UnicodeError:
        return False
    if not decoded.isprintable() or "\\" in decoded:
        return False
    parts = decoded.partition("?")[0][1:].removesuffix("/").split("/")
    return all(part and not part.startswith(".") for part in parts) and not resource(
        path, items, False
    )


def parse_responses(data, items):
    """Validate before launching the browser and again inside the private network."""
    if len(data) > RESPONSE_LIMIT:
        raise ValueError("Use a responses file of up to 1 MiB.")
    try:
        table = json.loads(data.decode("utf-8"), object_pairs_hook=unique_object)
        # Reject non-finite numbers and unpaired surrogates, including in keys.
        json.dumps(table, allow_nan=False, ensure_ascii=False).encode()
    except (ValueError, RecursionError):
        raise ValueError(
            "Use valid UTF-8 JSON with unique keys for --responses."
        ) from None
    if not isinstance(table, dict) or not 1 <= len(table) <= 256:
        raise ValueError("Use a JSON object with 1 to 256 response paths.")
    responses = {}
    for number, (target, spec) in enumerate(table.items(), 1):
        if not valid_target(target, items):
            raise ValueError(
                f"Response {number} needs a root-relative path that does not match a site file or /case/compare."
            )
        if not isinstance(spec, dict) or spec.keys() - {"status", "json"}:
            raise ValueError(f"Use only status and json in response {number}.")
        status = spec.get("status", 200)
        if type(status) is not int or (
            status not in (200, 201, 202, 204) and not 400 <= status <= 599
        ):
            raise ValueError(
                f"Use 200, 201, 202, 204 or a status from 400 to 599 in response {number}."
            )
        if status == 204:
            if "json" in spec:
                raise ValueError(f"Remove json from response {number} for status 204.")
            body = None
        else:
            if "json" not in spec:
                raise ValueError(f"Add a json value to response {number}.")
            body = json.dumps(
                spec["json"], ensure_ascii=False, separators=(",", ":")
            ).encode()
        responses.setdefault(target.partition("?")[0], {})[target] = (status, body)
    return responses


def configure(server, archive):
    items = {entry.filename: entry for entry in archive.infolist()}
    manifest = items.pop(RESPONSES, None)
    server.responses = (
        parse_responses(archive.read(manifest), items) if manifest else {}
    )
    server.items = items
    server.archive = archive


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def wants_page(self):
        if self.headers.get("Sec-Fetch-Mode", "navigate") != "navigate":
            return False
        if self.headers.get("Sec-Fetch-Dest", "document") != "document":
            return False
        accept = self.headers.get("Accept", "")
        return any(item.strip().lower() == "text/html" for item in accept.split(","))

    def reply(self, status, content_type=None, length=None):
        self.send_response(status)
        if length is not None:
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(length))
        self.send_header("Content-Security-Policy", POLICY)
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Cache-Control", "no-store")
        self.end_headers()

    def do_GET(self):
        host = f"127.0.0.1:{self.server.server_port}"
        if (
            self.headers.get_all("Host") != [host]
            or self.requestline.split()[1] != self.path
        ):
            self.send_error(404)
            return
        if self.server.spa and self.path == "/case/compare":
            self.send_response(302)
            self.send_header("Location", "/")
            self.send_header("Content-Length", "0")
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            return
        variants = self.server.responses.get(self.path.partition("?")[0])
        if variants is not None:
            if self.path not in variants:
                self.send_error(404)
                return
            status, body = variants[self.path]
            if body is None:
                self.reply(status)
            else:
                self.reply(status, "application/json", len(body))
                if self.command == "GET":
                    self.wfile.write(body)
            return
        item = resource(
            self.path, self.server.items, self.server.spa and self.wants_page()
        )
        if not item:
            self.send_error(404)
            return
        entry = self.server.items[item]
        self.reply(200, mime(item), entry.file_size)
        if self.command == "GET":
            self.wfile.write(self.server.archive.read(entry))

    do_HEAD = do_GET


def serve(engines, zoom, spa, steps):
    # Reached only in the second process, after bubblewrap unshares the network.
    devices = Path("/proc/net/dev").read_text().splitlines()[2:]
    if [dev.split(":")[0].strip() for dev in devices] != ["lo"]:
        raise ValueError("The test server needs a private loopback network.")
    with (
        ZipFile(sys.stdin.buffer) as archive,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server,
    ):
        configure(server, archive)
        server.spa = spa
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            return sp.call(
                [
                    "/app/mellow-desktop",
                    "--compare-fixture",
                    str(server.server_port),
                    engines,
                    zoom,
                    *steps,
                ],
                stdin=sp.DEVNULL,
                env=dict(
                    os.environ,
                    MELLOW_STATIC_ENTRY=f"http://127.0.0.1:{server.server_port}/case/compare",
                ),
            )
        finally:
            server.shutdown()


@contextlib.contextmanager
def process(*command, **kwargs):
    child = sp.Popen(command, **kwargs)
    try:
        yield child
    finally:
        if child.poll() is None:
            child.terminate()
            try:
                child.wait(timeout=4)
            except sp.TimeoutExpired:
                child.kill()
                child.wait()
        if child.stdout:
            child.stdout.close()


def parent_socket():
    name = os.environ.get("WAYLAND_DISPLAY")
    if name:
        path = Path(name)
        if not path.is_absolute():
            path = Path(os.environ.get("XDG_RUNTIME_DIR", "")) / path
        if path.is_absolute() and path.is_socket():
            return path
    raise ValueError("Run this in a Wayland session, or use --save with no display.")


def sway(env, *args):
    return json.loads(
        sp.check_output(
            ["swaymsg", "-s", env["SWAYSOCK"], "-r", *args], env=env, timeout=5
        )
    )


@contextlib.contextmanager
def display(headless, width, height):
    # The browser only sees a nested compositor. The host bus, clipboard,
    # Wayland socket, Sway command socket and input devices stay outside.
    with tempfile.TemporaryDirectory(prefix="mellow-", dir="/tmp") as work:
        root = Path(work)
        config = root / "sway.conf"
        config.write_text(
            f"output * mode {width}x{height}\n"
            "default_border none\nswaybg_command -\nxwayland disable\nfocus_follows_mouse no\n"
        )
        env = {k: os.environ[k] for k in ("PATH", "LD_LIBRARY_PATH") if k in os.environ}
        env.update(
            LANG="C.UTF-8",
            HOME=work,
            XDG_RUNTIME_DIR=work,
            WLR_RENDERER="pixman",
            WLR_BACKENDS="headless" if headless else "wayland",
            WLR_WL_OUTPUTS="1",
            WLR_HEADLESS_OUTPUTS="1",
        )
        if not headless:
            env["WAYLAND_DISPLAY"] = str(parent_socket())
        with process("sway", "-c", config, stdin=sp.DEVNULL, env=env) as compositor:
            until = time.monotonic() + 10
            while time.monotonic() < until and compositor.poll() is None:
                socket = next(
                    (p for p in root.glob("wayland-*") if p.is_socket()), None
                )
                ipc = next(root.glob(f"sway-ipc.*.{compositor.pid}.sock"), None)
                if socket and ipc:
                    break
                time.sleep(0.05)
            else:
                raise RuntimeError("The private Sway display did not start.")
            env.update(WAYLAND_DISPLAY=str(socket), SWAYSOCK=str(ipc))
            outputs = sway(env, "-t", "get_outputs")
            if len(outputs) != 1 or (headless and outputs[0]["name"] != "HEADLESS-1"):
                raise RuntimeError("Expected one private Sway output.")
            yield env, compositor


STOPS = {
    "Page": "The pages went to different addresses.",
    "Focus": "Different controls have focus.",
    "Layout": "The target is outside the pane, covered or has moved.",
    "Control": "The controls don’t match.",
    "Sensitive": "Forms and sensitive controls stay in one pane.",
    "Prompt": "The page requested a dialog, file or new window.",
    "Interrupted": "The engine stopped accepting input.",
    "Timeout": "The engine took too long to respond.",
    "Paused": "Each pane is used separately.",
    "Drag": "Something was dragged to another place on the page.",
}


def steps_for_capture(steps, engines):
    """Send only a fixed vocabulary and decimal numbers to the offline app."""
    if len(steps) > 32:
        raise ValueError("Use up to 32 steps per comparison.")
    result = []
    waiting = 0

    def number(token, low=0, high=65535):
        return (
            re.fullmatch(r"-?[0-9]{1,5}" if low < 0 else r"[0-9]{1,5}", token)
            is not None
            and low <= int(token) <= high
        )

    for index, words in enumerate(steps, 1):
        match words:
            case ["click" | "hover" | "sample", x, y]:
                valid = number(x) and number(y)
            case ["drag", x, y, x2, y2]:
                valid = all(number(value) for value in (x, y, x2, y2))
            case ["scroll", x, y, delta]:
                valid = (
                    number(x)
                    and number(y)
                    and number(delta, -720, 720)
                    and int(delta) != 0
                )
            case ["key", key]:
                valid = key in (
                    "Tab",
                    "BackTab",
                    "Left",
                    "Right",
                    "Up",
                    "Down",
                    "Home",
                    "End",
                )
            case ["differences"] | ["differences", "exact"]:
                valid = index == len(steps)
            case ["lead", engine]:
                valid = engine in engines
            case ["viewport", "fit"]:
                valid = True
            case ["viewport", w, h]:
                valid = (
                    number(w, 160, 1920)
                    and number(h, 120, 1920)
                    and int(w) * int(h) <= 1920 * 1200
                )
            case ["zoom", percent]:
                valid = number(percent, 50, 200)
            case ["wait", ms]:
                valid = number(ms, 1, 5000)
                if valid:
                    waiting += int(ms)
            case _:
                valid = False
        if not valid:
            raise ValueError(
                f"Check the arguments to step {index}. See --help for the available steps."
            )
        if waiting > 15_000:
            raise ValueError("Keep the total wait time to 15 seconds or less.")
        result.append(" ".join(words))
    return result


def sample_status(line, count):
    """None means waiting, an empty string means success. Stop messages
    never include a page title, URL, log line or caller-provided string.
    """
    if line == b"MELLOW_SAMPLE failed\n":
        raise RuntimeError("An engine stopped before the comparison was ready.")
    if not count:
        return "" if line == b"MELLOW_SAMPLE ready\n" else None
    if line == f"MELLOW_SAMPLE complete {count}\n".encode():
        return ""
    stop = re.fullmatch(
        rb"MELLOW_SAMPLE stopped ([0-9]{1,2}) ([A-Za-z]+) ([A-Za-z]+)\n", line
    )
    if stop:
        index, engine, reason = [word.decode("ascii") for word in stop.groups()]
        if engine in ENGINES and 1 <= int(index) <= count and reason in STOPS:
            return f"Stopped at step {index} in {engine}. {STOPS[reason]}"
    return None


def difference_report(line, count, engines):
    """Only print results for the selected engines and bounded pixel counts."""
    leader = re.fullmatch(
        rb"MELLOW_SAMPLE differences ([0-9]{1,2}) ([A-Za-z]+)((?: [A-Za-z]+ [0-9]{1,8} [0-9]{1,8}){1,3})\n",
        line,
    )
    if not leader or int(leader[1]) != count:
        return None
    reference = leader[2].decode("ascii")
    if reference not in engines:
        return None
    pending = set(engines) - {reference}
    values = iter(leader[3].decode("ascii").split())
    report = []
    for name in values:
        changed, total = int(next(values)), int(next(values))
        if name not in pending or not (1 <= total <= 4096 * 2560 and changed <= total):
            return None
        pending.remove(name)
        report.append(f"{name} vs {reference} · {changed} of {total} pixels differ")
    return None if pending else report


def first_frame(child, compositor, delay, count=0, compare=()):
    until = time.monotonic() + (90 if count else 45)
    ready = status = None
    report = None
    with selectors.DefaultSelector() as selector:
        selector.register(child.stdout, selectors.EVENT_READ)
        while (
            child.poll() is None
            and compositor.poll() is None
            and time.monotonic() < until
        ):
            if selector.select(timeout=0.1):
                line = child.stdout.readline(1024)
                if not line:
                    break
                if line.startswith(b"MELLOW_SAMPLE "):
                    status = sample_status(line, count)
                    if compare and not status:
                        report = difference_report(line, count, compare)
                        status = "" if report else None
                    ready = time.monotonic() if status is not None else None
            if ready is not None and time.monotonic() >= ready + (
                0.3 if status else delay
            ):
                return status, report if not status else None
    raise RuntimeError(
        "The comparison didn’t finish. Use --verbose to see the engine logs."
    )


def run(args, sandbox):
    if args.save and (args.save.suffix != ".png" or args.save.exists()):
        raise ValueError("Choose a new PNG file for --save.")
    with os.fdopen(os.memfd_create("static-assets"), "w+b") as site:
        snapshot(args.site, site, args.responses)
        with display(bool(args.save), args.width, args.height) as (env, compositor):
            command = [
                *sandbox,
                "--ro-bind",
                env["WAYLAND_DISPLAY"],
                "/tmp/lab-display",
                "--setenv",
                "WAYLAND_DISPLAY",
                "lab-display",
                "--ro-bind",
                str(Path(__file__).absolute()),
                "/server.py",
                "--chdir",
                "/tmp",
                "--",
                "python3",
                "-I",
                "/server.py",
                "--serve",
                ",".join(args.engines),
                str(args.zoom),
                "spa" if args.spa else "files",
                *args.step,
            ]
            with process(
                *command,
                stdin=site,
                stdout=sp.PIPE,
                bufsize=0,
                stderr=None if args.verbose else sp.DEVNULL,
            ) as browser:
                differences = args.step and args.step[-1].split()[0] == "differences"
                stopped, report = first_frame(
                    browser, compositor, args.delay if args.save else 0, len(args.step),
                    args.engines if differences else (),
                )
                if args.save:
                    frame = sp.check_output(
                        ["grim", "-o", "HEADLESS-1", "-"], env=env, timeout=8
                    )
                    if (
                        not frame.startswith(b"\x89PNG\r\n\x1a\n")
                        or browser.poll() is not None
                    ):
                        raise RuntimeError("Could not capture the comparison.")
                    with args.save.open("xb") as output:
                        output.write(frame)
                    for summary in report or ():
                        print(summary)
                    print(f"Saved {', '.join(args.engines)} to {args.save}")
                    if stopped:
                        print(stopped, file=sys.stderr)
                        return 1
                    return 0
                print(f"{args.engines[0]} leads. Press Escape to close.", flush=True)
                while compositor.poll() is None and browser.poll() is None:
                    time.sleep(0.1)
                return browser.poll() or 0


def main(argv):
    if len(argv) >= 4 and argv[0] == "--serve" and argv[3] in ("files", "spa"):
        return serve(argv[1], argv[2], argv[3] == "spa", argv[4:])
    launcher = os.environ.get("MELLOW_SITE_LAUNCHER", "scripts/ladybird-window.sh")
    parser = argparse.ArgumentParser(
        prog=launcher,
        allow_abbrev=False,
        epilog="""With --save, repeat --step to run up to 32 actions before the screenshot.
Use CSS pixels from the top left of the page in the leading pane.
  hover X Y       click X Y      drag X Y END_X END_Y
  scroll X Y DY   Scroll down with 1 to 720, up with -1 to -720.
  key NAME        Tab, BackTab, Left, Right, Up, Down, Home or End
  lead ENGINE     Choose one of the selected engines.
  zoom PERCENT    50 to 200
  viewport W H    Give every engine a fixed size. Put this first to set it before the page loads.
  viewport fit    Fit pages to their panes again.
  wait MS         1 to 5000 milliseconds, up to 15 seconds in total
  differences     Highlight differences from the leader. Use this last.
  differences exact   Count every pixel difference, including alpha.""",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument(
        "--site", type=Path, required=True, help="directory with index.html"
    )
    parser.add_argument(
        "--responses",
        type=Path,
        metavar="FILE",
        help="use a JSON file outside the site directory for offline GET and HEAD responses",
    )
    parser.add_argument(
        "--spa",
        action="store_true",
        help="start at / and serve index.html for unmatched single-page app routes",
    )
    parser.add_argument(
        "--engines",
        nargs="+",
        choices=ENGINES,
        default=ENGINES,
        help="Ladybird and at least one other engine. The first engine leads.",
    )
    parser.add_argument(
        "--save", type=Path, help="save a PNG on a private headless display"
    )
    parser.add_argument(
        "--step",
        nargs="+",
        action="append",
        default=[],
        metavar="ACTION",
        help="apply an action to all linked panes before saving the PNG",
    )
    parser.add_argument(
        "--verbose", action="store_true", help="show the engines’ diagnostic output"
    )
    parser.add_argument("--width", type=int, default=1820)
    parser.add_argument("--height", type=int, default=960)
    parser.add_argument(
        "--zoom", type=int, default=100, help="initial page zoom in percent (50 to 200)"
    )
    parser.add_argument(
        "--delay",
        type=float,
        default=0.75,
        help="seconds to wait after loading or the final step",
    )
    split = argv.index("--") if "--" in argv else len(argv)
    args = parser.parse_args(argv[:split])
    if (
        len(args.engines) != len(set(args.engines))
        or len(args.engines) < 2
        or "Ladybird" not in args.engines
    ):
        parser.error(
            "Choose Ladybird and at least one other engine. List each engine once."
        )
    if not (
        680 <= args.width <= 3840
        and 440 <= args.height <= 2160
        and 0 <= args.delay <= 20
    ):
        parser.error(
            "Use a size from 680×440 to 3840×2160 and a delay from 0 to 20 seconds."
        )
    if not 50 <= args.zoom <= 200:
        parser.error("Choose a zoom level from 50% to 200%.")
    if argv.count("--") != 1 or argv[split : split + 2] != ["--", "bwrap"]:
        parser.error(f"Use {launcher} to start the lab.")
    if args.step and not args.save:
        parser.error("Use --step with --save.")
    try:
        args.step = steps_for_capture(args.step, args.engines)
    except ValueError as error:
        parser.error(str(error))
    return run(args, argv[split + 1 :])


def interrupted(signum, _frame):
    raise SystemExit(128 + signum)


if __name__ == "__main__":
    for sig in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, interrupted)
    try:
        sys.exit(main(sys.argv[1:]))
    except (OSError, ValueError, RuntimeError, sp.SubprocessError) as error:
        sys.exit(str(error))
