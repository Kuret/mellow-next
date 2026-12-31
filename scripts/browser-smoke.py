#!/usr/bin/env python3
"""Exercise the browser and the relay with two real windows on a private display."""

import argparse
import json
import os
import re
import select
import shlex
import shutil
import signal
import socket
import sqlite3
import struct
import subprocess as sp
import sys
import tempfile
import time
import zlib
from collections import Counter
from contextlib import closing, contextmanager
from functools import partial
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from itertools import pairwise
from pathlib import Path
from threading import Event, Thread
from types import SimpleNamespace
from unittest.mock import patch

from site_tls import checks as tls_checks
from site_tls import identity
from typing_test import CHANGED, PRACTICE
from wayland_test import (
    BIN,
    ROOT,
    browser_display,
    checked,
    close_window,
    default_engine,
    focus_window,
    gecko_executable,
    has_pointer,
    headless_display,
    key,
    private_display,
    renderer_children,
    site_owners,
    suspended,
    test_directory_prefix,
    wait_for,
    windows,
)

WIDTH = 940
APP_ID = "app.mellownext"
EMPTY = "Mellow Next"
BLUE = "4979bc"
GREEN = "25ac82"
GECKO = "dc6d26"
PLUM = "8251ab"
ISOLATED_MARKER = "c57e98"
DRAFT = "four swifts"
PREEDIT = """<!doctype html><meta charset=utf-8><title>Preedit</title>
<style>body{background:#4979bc}</style><input id=field autofocus>
<script>
let spans = 0, ends = 0;
const colors = {"に":"#617db6","にほん🗾":"#743da0","日本":"#297655",
                "日本に":"#b6494f","日本a":"#48a8be","日本aに":"#994494","日本aにb":"#617448"};
function show(){
  document.body.style.background = colors[field.value] || "#f8052c";
  document.title = "Edits " + spans + "/" + ends;
}
field.addEventListener("compositionstart", () => ++spans);
field.addEventListener("compositionend", () => {++ends; setTimeout(show, 0)});
field.oninput=show;
let stale = "";
addEventListener("keyup", event => {
  if (["Enter","Escape","c"].includes(event.key)) stale += event.key;
  if (event.key === "b") document.title = stale ? "Stray " + stale : "Released b";
});
</script>"""
# Leave enough bytes for MIME detection before pausing the last chunk.
TRAIL = b"North ridge. 887 metres. Clear sky.\n" * 2048
CALL = """<!doctype html><meta charset="utf-8"><title>River call</title>
<style>body{margin:0;background:#4979bc;color:white;font:18px system-ui}
main{width:24em;max-width:84%;margin:30vh auto}h1{font-size:30px}
button{color:#12283c;background:#eef5ff;padding:12px 20px;font:inherit;border:0;border-radius:8px}</style>
<main><h1>River call</h1><p>Press Enter to test the camera and microphone.</p>
<button onclick="call()">Check devices</button></main>
<script>
let stream;
async function call(){
    if(stream){
        stream.getTracks().forEach(t=>t.stop());
        stream = undefined;
        document.title = "Call ended";
        return;
    }
    document.title = "Checking devices";
    try {
        stream=await navigator.mediaDevices.getUserMedia({video:true,audio:true});
        document.title=stream.getTracks().length===2 ? "In call" : "Missing a device";
    } catch (e) { document.title="Blocked "+e.name; }
}
addEventListener('keydown',e=>{if(e.key==="Enter"&&!e.ctrlKey&&!e.metaKey){e.preventDefault();call()}})
</script>"""
PICKER = """<!doctype html><title>Picker target</title>
<style>body{margin:0;background:#1470d0}
#target{position:absolute;background:#d06a10;left:30px;top:50px;width:312px;height:135px}</style>
<div id=target></div>
<script>
const element = document.getElementById("target");
const timer = setInterval(() => {
    if (getComputedStyle(element).display === "none") {
        clearInterval(timer);
        document.title = "Target hidden";
    }
}, 50);
</script>"""
JOURNAL = f"""<!doctype html>
<title>Lake journal</title>
<link rel="icon" type="image/png" href="/mark.png">
<style>body {{background:#{BLUE}}}</style>
<textarea id="draft" autofocus></textarea>
<script>draft.addEventListener("input", () => document.body.style.background =
    draft.value === "{DRAFT}" ? "#{GREEN}" : "#ffdddd")</script>"""
WIZARD = f"""<!doctype html><title>Field notes</title>
<style>body {{background:#{BLUE}}}</style><textarea id="draft" autofocus></textarea>
<script>
let first = true;
draft.addEventListener("input", () => {{
    if (first) {{
        first = false;
        history.pushState({{}}, "", "/notes?step=2");
    }}
    if (draft.value === "{DRAFT}") {{
        history.replaceState({{}}, "", "/notes?step=3#review");
        document.title = "Review notes";
        document.body.style.background = "#{GREEN}";
    }} else {{
        document.body.style.background = "#ffdddd";
    }}
}});
</script>"""
RESTORED = "3c8ea8"
# Colors are the only report. The text never reaches the title or the address.
# Only a document that Back kept alive still has both the script state and the
# text when a persisted pageshow arrives. A fresh load stays blue.
MEMO = f"""<!doctype html><title>Harbour memo</title>
<style>body {{background:#{BLUE}}} a {{position:fixed;left:8px;bottom:8px}}</style>
<textarea id="draft" autofocus></textarea><a href="/ridge">Marble Ridge</a>
<script>
let typed = false;
draft.addEventListener("input", () => {{
    typed = draft.value === "{DRAFT}";
    document.body.style.background = typed ? "#{GREEN}" : "#ffdddd";
}});
addEventListener("pageshow", event => {{
    if (event.persisted) document.body.style.background =
        typed && draft.value === "{DRAFT}" ? "#{RESTORED}" : "#f8052c";
}});
</script>"""
RIDGE = (
    f"<!doctype html><title>Marble Ridge</title><body bgcolor='#{PLUM}'>Marble Ridge"
)

# The test decides when this page changes its title. The color follows later,
# so a window that shows it has already received the title. The last request
# reports the change even when the window has stopped.
TIDE = f"""<!doctype html><title>High tide</title><body bgcolor='#{BLUE}'>
<script>
const turn = () => fetch("/wait-for-review").then(r => {{
    if (!r.ok) return turn();
    document.title = "Low tide";
    setTimeout(() => {{
        document.body.style.background = "#{GREEN}";
        fetch("/tide-turned");
    }}, 150);
}});
addEventListener("load", turn);
</script>"""
# The same signal sends this page away. It first rewrites its history entry
# and title, then leaves for the same server under its other loopback name,
# so the host in the address field changes with the document.
FERRY = f"""<!doctype html><title>Ferry dock</title><body bgcolor='#{BLUE}'>
<script>
const board = () => fetch("/wait-for-review").then(r => {{
    if (!r.ok) return board();
    history.replaceState(null, "", "/ferry?boarding");
    document.title = "Boarding";
    location.href = "http://localhost:" + location.port + "/ridge";
}});
addEventListener("load", board);
</script>"""


LINKS = f"""<!doctype html><title>Walks near the lake</title>
<style>body{{margin:0;background:#{BLUE};font:20px system-ui}}
a{{display:block;width:220px;padding:32px;background:#fff;margin:60px;color:#234}}
</style>
<a href="/lake">Lake journal</a>"""
ENTRY = f"""<!doctype html><title>An outside link</title><body bgcolor='#{BLUE}'>
<a href="/article" autofocus target="_blank">Follow</a>
<script>
if (document.cookie || localStorage.visit) document.body.style.background = 'red';
localStorage.visit = 'yes'; document.cookie = 'preview=1; SameSite=Lax';
</script>"""
ARTICLE_PAGE = """<!doctype html><title>Loose stone</title>
<link rel="icon" type="image/png" href="/mark.png">"""
ARTICLE = ARTICLE_PAGE + f"""<body bgcolor="#{PLUM}"><script>
if (localStorage.visit && document.cookie) document.body.style.background = '#{GREEN}';
</script>"""
ARTICLE_STATE = ARTICLE_PAGE + f"""<body><script>
const marker = localStorage.getItem('visit');
const cookie = document.cookie;
if (marker === 'yes' && cookie === 'preview=1') {{
    document.body.style.background = '#{GREEN}';
}} else if (marker === 'delta' && cookie === 'preview=delta') {{
    document.body.style.background = '#{ISOLATED_MARKER}';
}} else if (marker === null && cookie === '') {{
    document.body.style.background = '#{PLUM}';
}} else {{
    document.body.style.background = 'red';
}}
</script>"""

# A muted live video track with no network media, camera or microphone.
# The canvas is never attached to the document. Only frames that actually
# reach the video element can change the observed pixels.
MOVIE = """<!doctype html><title>Lookout</title>
<video id="movie" autoplay muted playsinline
 style="position:fixed;inset:0;width:100%;height:100%;object-fit:fill"></video>
<script>
const source = document.createElement('canvas');
source.width = 320; source.height = 192;
const paint = source.getContext('2d');
movie.onplaying = () => {
    if (window !== parent) parent.postMessage("playing", "*");
};
movie.srcObject = source.captureStream(12);
movie.onclick = event => {
    event.preventDefault();
    if (document.fullscreenElement) document.exitFullscreen();
    else movie.requestFullscreen();
};
document.onfullscreenchange = () => {
    movie.play();
    document.title = document.fullscreenElement ? 'At the cinema' : 'Lookout';
};
let frame = 0;
setInterval(() => {
    paint.fillStyle = frame++ % 10 < 5 ? '#f01e72' : '#12d4e5';
    paint.fillRect(0, 0, 320, 192);
}, 80)
</script>"""

ICON = bytes.fromhex("e448a4")


QUESTIONS = f"""<!doctype html><meta charset=utf-8><title>Trail notes</title>
<body bgcolor="#{BLUE}" style="color:white;font:18px system-ui;margin:16%">
    <h1>Summit trail</h1><p>Keep a note of your next stop.</p>
    <button onclick="edit()">Edit name</button>
    <script>
    function edit() {{
      const name = prompt("Name this lookout", "North ridge");
      document.title = name === "Willow pass" ? "Updated" : name === null ? "Canceled" : "Different";
    }}
    addEventListener("keydown", e => {{
      if (e.key === "p") edit();
      if (e.key === "c") document.title=confirm("Save this route?")?"Accepted":"Declined";
      if (e.key === "a") {{alert("Saved locally.");document.title="Dismissed";}}
      if (e.key === "m") alert("Clouds at dusk. ".repeat(120));
      if (e.key === "b") document.title="Active";
    }});
    </script>"""


def site_icon():
    def chunk(name, data):
        return (
            struct.pack(">I", len(data))
            + name
            + data
            + struct.pack(">I", zlib.crc32(name + data))
        )

    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", 24, 24, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress((b"\x00" + ICON * 24) * 24))
        + chunk(b"IEND", b"")
    )


@contextmanager
def movie_site(*, leave_page=None, webkit=False, players=1, finish_video_frame=None):
    # Reload the same URL with the player on a second origin, as an
    # embedded video would be on a news site. Keep the two counts separate.
    with site() as (media, loads, _):
        with site(
            leave_page=leave_page, webkit=webkit, player=media,
            finish_video_frame=finish_video_frame,
        ) as main:
            yield main
        assert loads == {"/lookout": players}, loads


@contextmanager
def site(
    *, leave_page=None, finish_download=None, webkit=False, secure=False,
    player=None, slow_comparison=None, comparison_sessions=False, finish_video_frame=None,
):
    visits = Counter()
    requests = Counter()

    class Page(BaseHTTPRequestHandler):
        def do_POST(self):
            if self.path == "/send":
                visits["POST"] += 1
                self.send_response(303)
                self.send_header("Location", "/receipt")
                self.end_headers()
                return
            if self.path != "/result":
                self.send_error(404)
                return
            visits["POST"] += 1
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.end_headers()
            self.wfile.write(
                b"<!doctype html><title>Posted</title><body bgcolor='#da884a'>Once"
            )

        def do_GET(self):
            if webkit:
                agent = self.headers.get("User-Agent", "")
                if "AppleWebKit/" not in agent or "Chrome/" in agent:
                    self.send_error(412, "Expected WebKit")
                    return
            requests[self.path] += 1
            if self.path == "/wait-for-review" and leave_page is not None:
                self.send_response(204 if leave_page.wait(timeout=12) else 408)
                self.end_headers()
                return
            if self.path in {"/fullscreen-frame/started", "/fullscreen-frame/loaded"}:
                self.send_response(204)
                self.end_headers()
                return
            if self.path == "/fullscreen-frame" and finish_video_frame is not None:
                # The child reports parsing this chunk before we finish its document.
                start = (
                    b'<!doctype html><meta charset=utf-8>'
                    b'<script>fetch("/fullscreen-frame/started")</script>'
                    + b" " * 2048
                )
                end = b'''<script>addEventListener("load", () =>
                    fetch("/fullscreen-frame/loaded"))</script>'''
                self.send_response(200)
                self.send_header("Content-Type", "text/html")
                self.send_header("Content-Length", str(len(start) + len(end)))
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                self.wfile.write(start)
                self.wfile.flush()
                if finish_video_frame.wait(timeout=25):
                    self.wfile.write(end)
                else:
                    requests["fullscreen-frame-timeout"] += 1
                return
            if self.path == "/report":
                if self.headers.get("Cookie") != "trail=lake":
                    self.send_error(403)
                    return
                requests["session"] += 1
                self.send_response(200)
                self.send_header("Content-Type", "application/octet-stream")
                self.send_header(
                    "Content-Disposition", 'attachment; filename="Trail notes.txt"'
                )
                self.send_header("Content-Length", str(len(TRAIL)))
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                if finish_download is not None and requests["/report"] == 2:
                    self.wfile.write(TRAIL[:-1])
                    self.wfile.flush()
                    if finish_download.wait(timeout=15):
                        self.wfile.write(TRAIL[-1:])
                else:
                    self.wfile.write(TRAIL)
                return
            if self.path.startswith("/observe/"):
                visits[self.path] += 1
                self.send_response(204)
                # Each engine gets a session cookie and a longer-lived one.
                # Return to start keeps both. A new comparison must get neither.
                if comparison_sessions:
                    event = re.fullmatch(r"/observe/([01])/(click|ready)", self.path)
                    if event:
                        lane, action = event.groups()
                        session, remember = f"test_session={lane}", f"test_remember={lane}"
                        if action == "click":
                            flags = "HttpOnly; Path=/; SameSite=Lax"
                            self.send_header("Set-Cookie", f"{session}; {flags}")
                            self.send_header("Set-Cookie", f"{remember}; Max-Age=3600; {flags}")
                        elif not (cookies := self.headers.get("Cookie")):
                            visits[f"/observe/{lane}/signed-out"] += 1
                        elif set(cookies.split("; ")) == {session, remember}:
                            visits[f"/observe/{lane}/signed-in"] += 1
                self.end_headers()
                return
            if self.path in [
                "/trail",
                "/compare.js",
                "/compare.css",
                "/stillwater.jpg",
                "/mark.svg",
            ]:
                path, kind = {
                    "/trail": ("crates/lab/src/trial/compare.html", "text/html"),
                    "/compare.js": (
                        "crates/lab/src/trial/compare.js",
                        "text/javascript",
                    ),
                    "/compare.css": ("crates/lab/src/trial/compare.css", "text/css"),
                    "/stillwater.jpg": ("artwork/stillwater.jpg", "image/jpeg"),
                    "/mark.svg": ("artwork/dusk.svg", "image/svg+xml"),
                }[self.path]
                content = (ROOT / path).read_bytes()
                if self.path == "/trail":
                    # Test instrumentation belongs to the disposable loopback fixture only.
                    content += b"""<script>
                  window.addEventListener("load",()=>{
                    const lane=CSS.supports("-moz-appearance","none")?1:0;
                    const signal=name=>fetch("/observe/"+lane+"/"+name);
                    const stop=document.getElementById("pass");
                    const light=document.getElementById("daylight");
                    stop.addEventListener("pointerenter",()=>signal("trailhover"));
                    stop.addEventListener("click",()=>signal("trailclick"));
                    light.addEventListener("input",()=>signal("traillight"));
                    const trail=document.getElementById("trail");
                    let reading=0;
                    function position() {
                      const row=trail.querySelector("[aria-current]");
                      if (!row) return;
                      const box=row.getBoundingClientRect();
                      const list=trail.getBoundingClientRect();
                      const middle=list.top + list.height / 2;
                      const offset=(middle-box.top) / box.height;
                      const index=Array.from(trail.children).indexOf(row);
                      const scaled=Math.round((index+offset)*1000);
                      const percent=Math.round(1000*trail.scrollTop/(trail.scrollHeight-trail.clientHeight));
                      signal("trailpos/"+(++reading)+"/"+Math.round(middle)+"/"+scaled+"/"+percent);
                    }
                    window.addEventListener("scroll",position);
                    trail.addEventListener("scroll",position);
                    position();
                    function size() {
                      const label=document.getElementById("viewport").textContent;
                      const w=Math.round(window.innerWidth);
                      const h=Math.round(window.innerHeight);
                      if (label!==w+" "+String.fromCharCode(215)+" "+h+" CSS px") {
                        signal("badsize");
                        return;
                      }
                      if (stop.getAttribute("aria-pressed")==="true")
                        signal("retained/"+w+"/"+h);
                    }
                    size();
                    window.addEventListener("resize",size);
                    signal("trailready");
                  });
                </script>"""
                self.send_response(200)
                self.send_header("Content-Type", kind)
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                self.wfile.write(content)
                return
            if self.path in ("/compare", "/case/compare"):
                visits[self.path] += 1
                if slow_comparison is not None and visits[self.path] == 3:
                    slow_comparison.wait(15)
                self.send_response(200)
                self.send_header("Content-Type", "text/html")
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                self.wfile.write(
                    (ROOT / "crates/host/tests/web/compare.html").read_bytes()
                )
                self.wfile.write(b"""<script>
                  const agent=navigator.userAgent;
                  const webkit=agent.includes("AppleWebKit")&&!agent.includes("Chrome/");
                  const lane=agent.includes("Ladybird/")?3:CSS.supports("-moz-appearance","none")?1:webkit?2:0;
                  const signal=name=>fetch("/observe/"+lane+"/"+name);
                  signal("ready");
                  addEventListener("popstate",()=>signal(location.hash?"forward":"back"));
                  const sample=document.createElement("input");
                  sample.id="query";
                  sample.type="search";
                  sample.style.cssText="left:33vw;top:8vh;width:16vw;height:14vh";
                  document.body.appendChild(sample);
                  sample.onclick=()=>signal("sample-click");
                  sample.onfocus=()=>signal("sample-focus");
                  sample.onbeforeinput=e=>signal("sample-before");
                  sample.oninput=()=>signal(sample.value==="Caf\\u00e9 42"?"sample-insert":"unexpected");
                  let wide=false;
                  addEventListener("resize", () => {
                    signal("viewport/"+innerWidth+"/"+innerHeight);
                    if (innerWidth > 750) {
                      wide = true;
                      signal("wide");
                    } else if (wide && innerWidth < 400) {
                      signal("narrow");
                    }
                  });
                  document.getElementById("secret").oninput=()=>signal("typed");
                  next.addEventListener("mouseenter",()=>signal("hover"));
                  next.addEventListener("click",()=>{
                    signal(sample.value?"filled":"empty");
                    signal("clicked-at/"+innerWidth+"/"+innerHeight);
                    signal("click");
                  });
                  rail.addEventListener("pointerup",()=>{if(dragging)signal("drag")});
                  const list=document.getElementById("list");
                  let eventId=0;
                  list.addEventListener("wheel",e=>{if(e.deltaY)signal("wheel")},{passive:true});
                  list.addEventListener("scroll",()=>{
                    signal("scroll");
                    const fraction = list.scrollTop / (list.scrollHeight-list.clientHeight);
                    signal("offset/"+(++eventId)+"/"+Math.round(10000*fraction));
                  });
                  document.getElementById("other").addEventListener("click",()=>signal("wrong"));
                </script>""")
                return
            if self.path == "/mark.png":
                self.send_response(200)
                self.send_header("Content-Type", "image/png")
                self.end_headers()
                self.wfile.write(site_icon())
                return
            if self.path in (
                "/field-check",
                "/field-check?save",
                "/field.js",
                "/storage-check/worker.js",
                "/field-check/exercise.js",
            ):
                kind = "text/javascript"
                field = ROOT / "crates/lab/src/trial"
                if self.path == "/field.js":
                    body = (field / "field.js").read_text()
                elif self.path == "/storage-check/worker.js":
                    body = (field / "field-worker.js").read_text()
                elif self.path == "/field-check/exercise.js":
                    # A new top-level navigation can withhold SameSite=Strict.
                    # Read the cookie from this same-origin subresource.
                    marker = re.search(
                        r"(?:^|; )__Secure-mellow-field=([A-F0-9]{6})(?:;|$)",
                        self.headers.get("Cookie", ""),
                    )
                    if marker:
                        requests["cookie"] += 1
                        requests[("marker", marker[1])] += 1
                    written = (
                        GECKO
                        if "Firefox/" in self.headers.get("User-Agent", "")
                        else BLUE
                    )
                    body = (
                        (ROOT / "scripts/tests/field-browser.js")
                        .read_text()
                        .replace("/* CHECK_TLS */[]", json.dumps(probes))
                        .replace("#EMPTY", "#" + PLUM)
                        .replace("#WRITTEN", "#" + written)
                        .replace("#MATCH", "#" + GREEN)
                    )
                else:
                    kind = "text/html; charset=utf-8"
                    visits[self.path] += 1
                    body = (
                        (field / "field.html")
                        .read_text()
                        .replace(
                            "<title>Field checks · Mellow Next", "<title>Loose stone"
                        )
                        .replace(
                            "</head>",
                            '<script src="/field-check/exercise.js" defer></script></head>',
                        )
                        .replace('<div class="sky">', '<div hidden class="sky">')
                        .replace("<main>", "<main hidden>")
                    )
                self.send_response(200)
                self.send_header("Content-Type", kind)
                self.send_header("Cache-Control", "private, no-store")
                self.send_header(
                    "Content-Security-Policy",
                    "default-src 'none'; script-src 'self'; style-src 'self'; "
                    f"img-src 'self'; media-src blob:; connect-src {origins}; "
                    "base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
                )
                self.end_headers()
                self.wfile.write(body.encode())
                return
            if self.path in ("/entry", "/article") and self.headers.get("Cookie"):
                requests["cookie"] += 1
            body = {
                "/submit": """<!doctype html><meta charset=utf-8><title>Upload samples</title>
                    <body bgcolor='#"""
                + BLUE
                + """'>
                    <input type=file id=single><input type=file multiple id=many>
                    <script>
                    let target;
                    addEventListener('keydown',e=>{
                        if(e.key==='m')target=many;
                        if(e.key==='s')target=single;
                        if(e.key==='Enter' && target) {e.preventDefault();target.click();target=null;}
                    });
                    addEventListener("change",async e=>{
                        const files=e.target.files;
                        const values=await Promise.all([...files].map(f=>f.text()));
                        if(files[0].name!=='Trail notes.txt' || values[0]!=='Willow pass' ||
                            (files.length===2 && values[1]!=='distance,altitude')) {
                            document.title='Unexpected files';return;
                        }
                        await fetch('/shared',{cache:'no-store'});
                        document.title=files.length===2?'Shared two':'Shared one';
                    });
                    </script>""",
                "/shared": "OK",
                "/questions": QUESTIONS,
                "/booking": f"""<!doctype html><title>Booking</title><body bgcolor='#{BLUE}'>
                    <form method=post action="/send"><button autofocus>Send</button></form>""",
                "/receipt": f"""<!doctype html><title>Private receipt</title><body bgcolor='#{PLUM}'>
                    <button autofocus onclick="location.reload()">Refresh</button>
                    <script>setTimeout(() => {{
                        history.pushState(null, "", "/receipt?review")
                        document.body.bgColor = "#{GREEN}"
                    }}, 250)</script>""",
                "/receipt?review": """<!doctype html><title>Refreshed receipt</title>
                    <body bgcolor="#8251ab"><a href="/finished" autofocus>Next</a>
                    <script>setTimeout(() => {
                        history.replaceState(null, "", "/receipt?confirm")
                        document.body.bgColor = "#407861"
                    }, 250)
                    // Chromium can keep this document alive in the back/forward cache.
                    addEventListener("pageshow", event => {
                        if (!event.persisted || location.search !== "?confirm") return;
                        const edit = document.links[0];
                        edit.textContent = "Edit";
                        edit.onclick = e => {
                            e.preventDefault();
                            history.replaceState(null, "", "/receipt?corrected");
                            document.body.bgColor = "#7758bd";
                        };
                        edit.focus();
                        document.body.bgColor = "#9c65a5";
                    });</script>""",
                "/receipt?confirm": """<!doctype html><title>Review</title>
                    <body bgcolor="#9c65a5"><button autofocus onclick="
                        history.replaceState(null, '', '/receipt?corrected');
                        document.body.bgColor = '#7758bd'">Edit</button>""",
                "/finished": """<!doctype html><title>Trail guide</title><body bgcolor='#da884a'>Map""",
                "/form": f"""<!doctype html><body bgcolor='#{BLUE}'>
                    <form method=post action="/result"><button autofocus>Send</button></form>""",
                "/files": f"""<!doctype html><title>Trail map</title>
                    <body bgcolor='#{BLUE}'><a href="/report" autofocus>Download</a>""",
                "/links": LINKS,
                "/moving-links": LINKS
                + """
                    <script>fetch("/wait-for-review").then(r => {
                        if (r.ok) {
                            history.replaceState(null, "", "/later");
                            document.title = "Evening walks";
                        }
                    });
                    // A right click can focus the anchor. Distinguish the page
                    // receiving Enter from the vanished menu handling it.
                    addEventListener("keydown", event => {
                        if (event.key === "Enter") {
                            event.preventDefault();
                            document.title = "Page has focus";
                        }
                    })</script>""",
                "/entry": ENTRY,
                "/changing": f"""<!doctype html><title>Field notes</title><body bgcolor='#{BLUE}'>
                    <script>fetch("/wait-for-review").then(r => {{
                        if (r.ok) location.replace("/detour")
                    }})</script>""",
                "/detour": f"<!doctype html><title>Later address</title><body bgcolor='#{GREEN}'>",
                "/stay": ENTRY.replace("SameSite=Lax", "SameSite=Lax; Max-Age=86400"),
                "/article": ARTICLE,
                "/article?state": ARTICLE_STATE,
                "/entry?delta": ENTRY.replace("visit = 'yes'", "visit = 'delta'").replace(
                    "preview=1;", "preview=delta;"
                ),
                "/notes": WIZARD,
                "/notes?step=3": RIDGE.replace("Marble Ridge", "Review notes")
                + f"""
                <script>
                addEventListener("keydown", event => {{
                    if (event.key === "s") document.body.style.background = "#{GREEN}";
                }});
                </script>""",
                "/lantern": f"""<!doctype html><title>Alder lantern</title>
                <style>body{{margin:0;background:#{BLUE}}}</style><script>
                addEventListener("keydown", event => {{
                    const color = {{g: "#{GREEN}", m: "#{RESTORED}"}}[event.key];
                    if (color && !event.ctrlKey) document.body.style.background = color;
                }});
                </script>""",
                "/memo": MEMO,
                "/caption": JOURNAL + """<script>
                    let watching = false, delivered = 0;
                    for (const kind of ["keydown", "keyup"]) addEventListener(kind, e => {
                        if (watching && (e.key === " " || e.key === "Enter")) delivered++;
                        if (kind === "keyup" && e.key === "q") {
                            watching = true;
                            document.title = "Caption check";
                        }
                        if (kind === "keyup" && e.key === "x") {
                            document.title = "Page keys " + delivered;
                        }
                    });
                    requestAnimationFrame(() => {
                        draft.focus();
                        document.title = "Caption ready";
                    });
                </script>""",
                "/reader": (ROOT / "crates/host/tests/web/reader.html").read_text(),
                "/preedit": PREEDIT,
                "/practice": PRACTICE,
                "/another": CHANGED,
                "/call": CALL,
                "/picker": PICKER,
                "/neighbor": PICKER.replace("Picker target", "Neighbor").replace("1470d0", PLUM),
                "/lake": JOURNAL,
                "/lake?west": JOURNAL.replace("Lake journal", "West shore"),
                "/ridge": RIDGE,
                "/tide": TIDE,
                "/ferry": FERRY,
                "/lookout": MOVIE,
                "/summit": MOVIE,
            }.get(self.path)
            if self.path == "/lookout" and player and visits[self.path]:
                body = f"""<!doctype html><title>Player</title>
                  <script>
                  onmessage = event => {{
                    if (event.origin === "{player}" && event.source === frames[0] &&
                        event.data === "playing" && !document.fullscreenElement)
                      document.title = "Balcony";
                  }};
                  </script>
                  <iframe allowfullscreen allow="fullscreen; autoplay"
                    style="position:fixed;inset:0;width:95%;height:90%;border:none"
                    src="{player}/lookout"></iframe>
                  <script>
                  document.onfullscreenchange = () => document.title =
                    document.fullscreenElement ? 'At the cinema' : 'Balcony';
                  </script>"""
            elif self.path == "/lookout" and finish_video_frame is not None:
                body += """
                  <script>
                  addEventListener("keydown", function addFrame(event) {
                    if (event.key !== "b") return;
                    removeEventListener("keydown", addFrame);
                    const frame = document.createElement("iframe");
                    frame.hidden = true;
                    frame.src = "/fullscreen-frame";
                    document.body.append(frame);
                  });
                  </script>"""
            if not body:
                self.send_error(404)
                return
            visits[self.path] += 1
            if "Firefox/" in self.headers.get("User-Agent", ""):
                body = body.replace("#" + BLUE, "#" + GECKO)
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            if self.path == "/files":
                self.send_header(
                    "Set-Cookie", "trail=lake; HttpOnly; SameSite=Lax; Path=/"
                )
            # Chromium may refuse to keep a no-store document for Back.
            self.send_header(
                "Cache-Control", "no-cache" if self.path == "/memo" else "no-store"
            )
            self.end_headers()
            self.wfile.write(body.encode())

        def log_message(self, *_):
            pass

    directory = os.environ["MELLOW_FIXTURE_TLS"] if secure else None
    with (
        tls_checks(directory) as probes,
        ThreadingHTTPServer(("127.0.0.1", 0), Page) as server,
    ):
        scheme = "http"
        origins = " ".join(probes) or "'none'"
        if directory:
            server.socket = identity(directory).wrap_socket(server.socket, server_side=True)
            scheme = "https"
        thread = Thread(target=server.serve_forever)
        thread.start()
        try:
            yield f"{scheme}://127.0.0.1:{server.server_port}", visits, requests
        finally:
            server.shutdown()
            thread.join()


def wait(label, check):
    try:
        wait_for(check, seconds=15)
    except TimeoutError as error:
        raise TimeoutError(label, [w["name"] for w in windows(APP_ID)]) from error


class Window:
    def __init__(self, process, width=WIDTH):
        self.pid = process.pid
        wait("window launch", lambda: self.get() or process.poll() is not None)
        if process.poll() is not None:
            raise RuntimeError(
                f"Browser startup failed with exit status {process.returncode}"
            )
        if self.get()["rect"]["width"] != width:
            raise RuntimeError("Unexpected window size")

    def get(self):
        return next((w for w in windows(APP_ID) if w["pid"] == self.pid), None)

    def focus(self):
        focus_window(self.pid)
        wait("window focus", lambda: self.get()["focused"])

    def title(self, expected):
        wait(expected, lambda: self.get()["name"] == expected)

    def has_site_icon(self, top=79, height=422):
        origin = self.get()["rect"]["x"]
        ppm = checked("grim", "-g", f"{origin + 8},{top} 44x{height}", "-t", "ppm", "-")
        return ppm.count(ICON) >= 70

    def logger_toolbar(self, offset=598):
        # The blue filter in the pinned logger sits above the request list.
        origin = self.get()["rect"]["x"]
        ppm = checked("grim", "-g", f"{origin + offset},12 325x115", "-t", "ppm", "-")
        return ppm.count(bytes.fromhex("2d75db")) >= 48

    def pixel(self, shade, x=550, tolerance=2, y=140, *, different=False):
        origin = self.get()["rect"]["x"]
        expected = bytes.fromhex(shade)

        def painted():
            ppm = checked("grim", "-g", f"{origin + x},{y} 1x1", "-t", "ppm", "-")
            matches = all(
                abs(a - b) <= tolerance for a, b in zip(expected, ppm[-3:], strict=True)
            )
            return matches != different

        wait(f"page color {shade}", painted)


def choose_engine(gecko):
    key("e")
    steps = ["-k", "Down", "-s", "75"] * (2 if gecko else 1)
    checked("wtype", "-s", "100", *steps, "-k", "Return", "-s", "80")


QUIT_TITLE = "Close this window? · Mellow Next"
LOCK_TITLE = "Lock this Space? · Mellow Next"


def confirm_quit(window):
    window.title(QUIT_TITLE)
    checked("wtype", "-s", "100", "-k", "Right", "-s", "70", "-k", "Return")


def exercise_engine_checks(root, mixed):
    with (
        site() as (base, visits, _),
        private_display(root, 2, WIDTH) as (start, db),
    ):
        processes = []
        for i in (1, 2):
            processes.append(
                start(
                    f"peer-{i}",
                    BIN / "mellow-desktop",
                    "--data",
                    root / f"db-{i}",
                    "--profile",
                    db / f"peer-{i}.mellow.json",
                )
            )
            wait("window layout", lambda n=i: len(windows(APP_ID)) == n)
        first, second = processes
        left, right = map(Window, processes)
        left.focus()
        time.sleep(0.3)
        if mixed:
            default_engine(True)
        key("t", value=base + "/lake")
        left.title("Lake journal · Mellow Next")
        left.pixel(GECKO if mixed else BLUE)
        cef = Path(os.environ["MELLOW_CEF_OSR"]).resolve()
        original = renderer_children(first, cef)

        def enter():
            checked("wtype", "-s", "120", "-k", "Home", "-s", "80", "-k", "Return")

        def offered(label):
            r = left.get()["rect"]
            time.sleep(0.4)
            capture = checked("grim", "-s", "2", "-g", f"{r['x']},0 {WIDTH}x760", "-")
            text = sp.run(
                ["tesseract", "stdin", "stdout", "--psm", "11"],
                input=capture, capture_output=True, timeout=6, check=True,
            ).stdout.decode()
            return label in re.sub("[^a-z]", "", text.lower())

        expected = checked(str(BIN / "mellow-desktop"), "--version").strip()
        key("l", value="> version")
        wait(
            "copy browser version",
            lambda: sp.run(
                ["wl-paste", "--no-newline"], capture_output=True, timeout=4, check=False,
            ).stdout == expected,
        )
        key("l", value="> check engines")
        enter()
        wait("disposable profile", lambda: renderer_children(first, cef) - original)
        assert len(list(root.glob("mellow-check-*"))) == 1
        enter()
        wait("cancel diagnostic", lambda: renderer_children(first, cef) == original)
        wait("retry button", lambda: offered("runagain"))
        assert not list(root.glob("mellow-check-*"))
        enter()
        wait("another disposable profile", lambda: renderer_children(first, cef) - original)
        checked("wtype", "-s", "60", "-k", "Escape")
        left.pixel(GECKO if mixed else BLUE)
        key("t", value="> check engines")
        wait_for(lambda: offered("copyresults"), seconds=125)
        enter()
        time.sleep(0.3)
        report = checked("wl-paste", "--no-newline").decode()
        assert "Engine checks" in report and "Failed" not in report, report
        assert not list(root.glob("mellow-check-*"))
        expected = ["Chromium", "Gecko"]
        if os.getenv("MELLOW_WEBKIT"):
            expected.append("WebKit")
        if os.getenv("MELLOW_CEF_UBO"):
            expected.append("Chromium + uBO")
        for name in expected:
            assert re.search(rf"^{re.escape(name)} [\d.]+ · Passed", report, re.MULTILINE), report
            assert re.search(
                rf"^{re.escape(name)} · processes=[1-9]\d*, NoNewPrivs=true, "
                r"no effective capabilities=true, seccomp filter=true, extra filter=yes$",
                report,
                re.MULTILINE,
            ), report
        assert base not in report and str(root) not in report and "Lake" not in report
        left.pixel(GECKO if mixed else BLUE)
        left.title("Lake journal · Mellow Next")
        assert renderer_children(first, cef) == original
        assert not renderer_children(second, cef)
        assert visits["/lake"] == 1
        right.focus()
        key("1")
        right.title("Lake journal · Mellow Next")
        right.pixel(GECKO if mixed else BLUE)
        assert visits["/lake"] == 2
        print(report)


def exercise_quit(root, mixed):
    with (
        site() as (base, visits, _),
        private_display(root, 2, WIDTH) as (start, db),
    ):

        def launch(i):
            return start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )

        first = launch(1)
        wait("first window", lambda: len(windows(APP_ID)) == 1)
        second = launch(2)
        wait("peer window", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)
        time.sleep(0.35)
        left.focus()
        if mixed:
            default_engine(True)
        key("t", value=base + "/lake")
        journal = "Lake journal · Mellow Next"
        left.title(journal)
        left.pixel(GECKO if mixed else BLUE)
        checked("wtype", "-s", "180", "-d", "20", DRAFT)
        left.pixel(GREEN)
        key("q")
        left.title(QUIT_TITLE)
        # Input while the confirmation is visible cannot reach the page.
        checked("wtype", "-s", "120", "-d", "18", "extra", "-k", "Return")
        left.title(journal)
        left.pixel(GREEN)
        assert visits["/lake"] == 1, visits
        key("t", value="> new isolated")
        checked(
            "wtype", "-s", "160", "-d", "10", "Workshop", "-s", "80", "-k", "Return"
        )
        space = "Workshop · Isolated Space · Mellow Next"
        left.title(space)
        close_window(left.pid)
        left.title(QUIT_TITLE)
        checked("wtype", "-s", "120", "-k", "Escape")
        left.title(space)
        key("t", value="> back to spaces")
        left.title(journal)
        left.pixel(GREEN)
        print(
            "A parked draft survives a window-manager close and a cancelled keyboard quit."
        )
        right.focus()
        key("q")
        assert second.wait(timeout=8) == 0
        left.focus()
        key("q")
        confirm_quit(left)
        assert first.wait(timeout=12) == 0
        print(
            "Clean windows close immediately. A separate confirmation discards the edited page."
        )


def exercise(root, mixed):
    with (
        site() as (base, visits, requests),
        private_display(root, 2, WIDTH) as (start, db),
    ):
        clients = []
        attempted = root / "failed-start"
        unavailable = root / "broken-helper"
        if mixed:
            unavailable.write_text(
                "#!/bin/sh\n: > " + shlex.quote(str(attempted)) + "\nexit 9\n"
            )
            unavailable.chmod(0o700)
        for i in (1, 2):
            process = start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
                env=dict(os.environ, MELLOW_GECKO=str(unavailable))
                if i == 1 and mixed
                else None,
            )
            wait("window layout", lambda expected=i: len(windows(APP_ID)) == expected)
            clients.append(process)
        left, right = map(Window, clients)
        time.sleep(0.35)
        left.focus()
        key("t", value=base + "/lake")
        left.title("Lake journal · Mellow Next")
        left.pixel(BLUE)
        time.sleep(0.3)
        right.title(EMPTY)
        assert visits == {"/lake": 1}, visits
        wait("local favicon", left.has_site_icon)
        assert not right.has_site_icon()
        right.focus()
        key("1")
        right.title("Lake journal · Mellow Next")
        right.pixel(BLUE)
        assert visits == {"/lake": 2}, visits
        wait("peer favicon", right.has_site_icon)
        right.focus()
        key("q")
        clients[1].wait(timeout=8)
        history = requests.copy()
        # Seed Sway's virtual keyboard again for the new Wayland connection.
        # With no physical inputs GPUI otherwise sees a seat with no keymap.
        start("keyboard-restored", "wtype", "-k", "Escape", "-s", "3600000")
        time.sleep(0.25)
        right = Window(
            start(
                "peer-restored",
                BIN / "mellow-desktop",
                "--data",
                root / "db-2",
                "--profile",
                db / "peer-2.mellow.json",
            )
        )
        wait("restored favicon", right.has_site_icon)
        time.sleep(0.25)
        assert requests == history, (requests, history)
        right.focus()
        key("1")
        right.pixel(BLUE)
        assert visits["/lake"] == 3, visits
        print(
            "A restart restores the local icon without requesting the site or its icon."
        )
        print(
            "A remote open leaves the other window on its start page until selection."
        )

        left.focus()
        checked("wtype", "-s", "80", "-d", "25", DRAFT)
        left.pixel(GREEN)
        right.focus()
        key("w")
        right.title(EMPTY)
        left.title(EMPTY)
        left.pixel(GREEN)
        assert visits["/lake"] == 3, visits
        key("t", shift=True)
        right.title("Lake journal · Mellow Next")
        right.pixel(BLUE)
        left.pixel(GREEN)
        assert visits["/lake"] == 4, visits
        print(
            "A remote close keeps the local draft live. Reopening starts a clean document."
        )

        left.focus()
        key("1")
        left.pixel(BLUE)
        right.focus()
        key("l", value=base + "/ridge")
        right.title("Marble Ridge · Mellow Next")
        left.title("Marble Ridge · Mellow Next")
        right.pixel(PLUM)
        left.pixel(PLUM)
        time.sleep(0.3)
        assert visits == {"/lake": 5, "/ridge": 2}, visits
        left.focus()
        print("A live tab follows a peer navigation once without being selected again.")

        key("t", value=base + "/lake")
        left.pixel(BLUE)
        key("s", shift=True, value="ridge")
        left.pixel(BLUE, x=375)
        left.pixel(PLUM, x=775)
        right.pixel(PLUM, x=WIDTH - 120)
        assert visits["/lake"] == 6, visits
        right.focus()
        key("1")
        right.pixel(BLUE, x=375)
        right.pixel(PLUM, x=775)
        assert visits["/lake"] == 7, visits
        print("Both panes render in both windows after a deliberate local selection.")
        if mixed:
            # Switch exactly the Lake document. The other peer's live Lake
            # tab, as well as both Ridge panes, must keep their backends.
            right.focus()
            key("2")
            choose_engine(True)
            right.pixel(GECKO, x=375)
            right.pixel(PLUM, x=775)
            left.pixel(BLUE, x=375)
            time.sleep(0.4)
            assert visits == {"/lake": 8, "/ridge": 2}, visits
            if not os.getenv("MELLOW_WEBKIT"):
                # This choice is for another device. It must not move this
                # live Gecko session back to the local Chromium default.
                key("e")
                checked("wtype", "-s", "100", *(["-k", "Down", "-s", "75"] * 3),
                        "-k", "Return", "-s", "400")
                right.pixel(GECKO, x=375)
                choose_engine(True)
                right.pixel(GECKO, x=375)
                assert visits == {"/lake": 8, "/ridge": 2}, visits
            checked("wtype", "-s", "90", "-d", "25", DRAFT)
            right.pixel(GREEN, x=375)
            choose_engine(False)
            checked("wtype", "-s", "80", "-k", "Return")
            right.pixel(GREEN, x=375)
            time.sleep(0.3)
            assert visits["/lake"] == 8, visits
            choose_engine(False)
            checked("wtype", "-s", "80", "-k", "Down", "-s", "80", "-k", "Return")
            right.pixel(BLUE, x=375)
            right.pixel(PLUM, x=775)
            assert visits == {"/lake": 9, "/ridge": 2}, visits
            key("t", value="> recovered")
            right.pixel(GREEN)
            checked("wtype", "-s", "90", "x")
            right.pixel("ffdddd")
            key("2")
            right.pixel(BLUE, x=375)
            right.pixel(PLUM, x=775)
            assert visits == {"/lake": 9, "/ridge": 2}, visits
            print(
                "Switching one pane keeps its neighbor live. The original draft stays editable in Recovered on this device."
            )
            left.focus()
            key("2")
            left.pixel(BLUE, x=375)
            checked("wtype", "-s", "100", "-d", "20", DRAFT)
            left.pixel(GREEN, x=375)
            choose_engine(True)
            checked("wtype", "-s", "80", "-k", "Down", "-s", "80", "-k", "Return")
            wait("failed renderer launch", attempted.exists)
            time.sleep(0.45)
            left.pixel(GREEN, x=375)
            checked("wtype", "-s", "80", "x")
            left.pixel("ffdddd", x=375)
            left.pixel(PLUM, x=775)
            right.pixel(BLUE, x=375)
            assert visits == {"/lake": 9, "/ridge": 2}, visits
            print("A failed engine switch leaves the original draft editable.")

            right.focus()
            key("t", value=base + "/lake")
            right.pixel(BLUE)
            checked("wtype", "-s", "90", "-d", "20", DRAFT)
            right.pixel(GREEN)
            key("e")
            steps = ["-k", "Down", "-s", "75"] * 4
            checked("wtype", "-s", "100", *steps, "-k", "Return")
            right.pixel(GECKO, x=775)
            right.pixel(GREEN, x=375)
            time.sleep(0.35)
            left.pixel("ffdddd", x=375)
            left.pixel(PLUM, x=775)
            assert visits == {"/lake": 11, "/ridge": 2}, visits
            print(
                "Compare opens the same address in Gecko. The Chromium draft stays editable."
            )
            key("t", value="> logger")
            wait("uBlock Origin logger", right.logger_toolbar)
            # A Finder left on screen would dim the neighboring pane.
            right.pixel(GREEN, x=375)
            checked("wtype", "-s", "90", "-k", "Escape")
            right.pixel(GECKO, x=775)
            right.pixel(GREEN, x=375)
            assert visits == {"/lake": 11, "/ridge": 2}, visits
            print(
                "The uBlock Origin logger opens in one pane. Escape returns to the same page."
            )

            key("t", value=base + "/lake")
            right.pixel(BLUE)
            left.focus()
            default_engine(True)
            right.pixel(BLUE)
            assert visits["/lake"] == 12, visits
            right.focus()
            key("r")
            right.pixel(GECKO)
            assert visits["/lake"] == 13, visits
            left.focus()
            default_engine(False)
            right.pixel(GECKO)
            assert visits["/lake"] == 13, visits
            right.focus()
            key("l", value=base + "/lake?west")
            right.pixel(BLUE)
            right.title("West shore · Mellow Next")
            assert visits["/lake?west"] == 1, visits
            print(
                "A remote default changes the next local reload or address entry. It never refreshes a live page."
            )

            left.focus()
            # Remove the failed override first, then change the default.
            # The next deliberate load should try this new preference.
            key("e")
            checked("wtype", "-s", "100", "-k", "Return", "-s", "240")
            default_engine(True)
            attempted.unlink()
            key("l", value=base + "/lake?west")
            checked("wtype", "-s", "80", "-k", "Down", "-s", "80", "-k", "Return")
            wait("failed renderer navigation", attempted.exists)
            time.sleep(0.35)
            left.pixel("ffdddd", x=375)
            assert visits["/lake?west"] == 1, visits
            print(
                "An unavailable renderer keeps the draft open without publishing a new address."
            )
            default_engine(False)
        left.focus()
        key("t", value="> recovered")
        left.pixel(GREEN)
        before = visits.copy()
        key("t", value="> reopen address")
        left.title("Lake journal · Mellow Next")
        left.pixel(BLUE)
        time.sleep(0.35)
        assert visits == before + Counter({"/lake": 1}), visits
        key("t", value="> recovered")
        left.pixel(GREEN)
        checked("wtype", "-s", "90", "x")
        left.pixel("ffdddd")
        key("n", shift=True, value="New space")
        left.title(EMPTY)
        # Recovered commands are scoped to this Space. An unmatched local
        # command stays in Finder instead of starting a search.
        key("t", value="> recovered")
        time.sleep(0.25)
        checked("wtype", "-k", "Escape")
        assert left.get()["name"] == EMPTY
        assert visits == before + Counter({"/lake": 1}), visits
        print("Reopening an address leaves the draft editable in the original Space.")
        if mixed:
            key("t", value=base + "/lake")
            left.pixel(BLUE)
            attempted.unlink()
            choose_engine(True)
            wait("failed switch on a clean page", attempted.exists)
            time.sleep(0.45)
            left.pixel(BLUE)
            attempted.unlink()
            before = visits.copy()
            key("r")
            wait("reload in the running engine", lambda: visits["/lake"] == before["/lake"] + 1)
            key("l", value=base + "/lake?west")
            left.title("West shore · Mellow Next")
            left.pixel(BLUE)
            assert not attempted.exists()
            assert visits == before + Counter({"/lake": 1, "/lake?west": 1}), visits
            # Let Esc cancel a real pending launch, before it returns an error.
            unavailable.write_text(
                "#!/bin/sh\n: > " + shlex.quote(str(attempted)) + "\nexec sleep 8\n"
            )
            choose_engine(True)
            wait("explicit retry after a failed switch", attempted.exists)
            checked("wtype", "-s", "100", "-k", "Escape", "-s", "130")
            attempted.unlink()
            before = visits.copy()
            key("r")
            wait("reload after cancelling", lambda: visits["/lake?west"] == before["/lake?west"] + 1)
            assert not attempted.exists()
            left.pixel(BLUE)
        for window in (right, left):
            window.focus()
            key("q")
            if window is left or mixed:
                confirm_quit(window)
            wait("clean window close", lambda client=window: not client.get())


def tools_windows():
    return windows("chromium-browser")


def check_private_page():
    checked("wtype", "-s", "75", "-k", "F12", "-s", "260")
    key("i", shift=True)
    time.sleep(0.35)
    assert not tools_windows()


def helper_binary(mixed):
    binary = Path(
        os.environ.get("MELLOW_GECKO", BIN / "gecko/firefox")
        if mixed
        else os.environ["MELLOW_CEF_OSR"]
    ).resolve()
    return gecko_executable(binary) if mixed else binary


def exercise_link(root, mixed, change_server=False):
    """Use only the visible actions, including QR and digit confirmation."""
    with (
        site() as (base, visits, _),
        headless_display(root, 2 * WIDTH, keyring=True) as start,
    ):
        relay = BIN / "mellow-relay"
        directory = root / "test-relay"
        if change_server:
            with socket.socket() as reserve:
                reserve.bind(("127.0.0.1", 0))
                host = f"127.0.0.1:{reserve.getsockname()[1]}"
            checked(relay, "init-direct", directory, host)
            db = directory / "relay.sqlite"
            setup = directory / "setup-code.txt"
            start("personal", relay, "serve-direct", directory, host)
            wait_for(lambda: "listening" in (root / "personal").read_text())
        else:
            db = root / "personal.sqlite3"
            checked(relay, "init", db, "ws://127.0.0.1:1/v1/live", root / "unused")
            (root / "unused").unlink()
            start("personal", relay, "serve", db, "127.0.0.1:0")
            endpoint = wait_for(lambda: (root / "personal").read_text().strip()).split()[-1]
            setup = root / "setup"
            checked(relay, "reissue", db, f"ws://{endpoint}/v1/live", setup)
        start("keyboard", "wtype", "-k", "Escape", "-s", "3600000")
        time.sleep(0.25)

        def launch(i):
            return start(
                f"link-{i}", BIN / "mellow-desktop", "--data", root / f"db-{i}"
            )

        def capture(peer):
            r = peer.get()["rect"]
            return checked(
                "grim",
                "-s",
                "2",
                "-g",
                f"{r['x'] + r['width'] // 2 - 235},42 470x670",
                "-",
            )

        def read(peer, region=None, mode="6", *, adaptive=False):
            # A global threshold can drop colored text when the desktop
            # wallpaper is visible above and below the shorter cards.
            options = ["-c", "thresholding_method=1"] if adaptive else []
            raw = sp.run(
                ["tesseract", "stdin", "stdout", "--psm", mode, *options],
                input=capture(peer)
                if region is None
                else checked("grim", "-s", "2", "-g", region, "-"),
                capture_output=True,
                timeout=4,
                check=True,
            )
            return " ".join(raw.stdout.decode().lower().split())

        def expect(peer, what):
            # OCR can join short words at fractional display scales.
            wait(
                what,
                lambda: any(
                    what.replace(" ", "")
                    in read(peer, mode=mode, adaptive=enhance).replace(" ", "")
                    for mode, enhance in (("6", False), ("6", True), ("11", False))
                ),
            )

        def enter():
            checked("wtype", "-s", "75", "-k", "Return", "-s", "140")

        def clipboard():
            return sp.run(
                ["wl-paste", "--no-newline"],
                capture_output=True,
                timeout=4,
                check=False,
            ).stdout

        def paste(code):
            # Neither process arguments nor test logs should contain a code.
            with sp.Popen(
                ["wl-copy", "--foreground", "--type", "text/plain;charset=utf-8"],
                stdin=sp.PIPE,
                stdout=sp.DEVNULL,
                stderr=sp.DEVNULL,
            ) as copier:
                try:
                    copier.stdin.write(code)
                    copier.stdin.close()
                    wait(
                        "clipboard",
                        lambda: clipboard() == code,
                    )
                    key("v")
                    time.sleep(0.18)
                    enter()
                finally:
                    copier.terminate()

        clients = []
        for i in [1, 2]:
            clients.append(launch(i))
            wait("window launch", lambda count=i: len(windows(APP_ID)) == count)
        left, right = map(Window, clients)
        time.sleep(0.35)
        left.focus()
        key("l", value=">link this device")
        expect(left, "link this device")
        paste(setup.read_bytes())
        setup.unlink()
        expect(left, "start personal sync")
        assert not (root / "db-1" / "paired.mellow.json").exists()
        enter()
        wait("install first", lambda: (root / "db-1" / "paired.mellow.json").exists())
        time.sleep(0.25)
        key("l", value=">add a device")
        expect(left, "add a device")
        enter()
        expect(left, "link another device")
        raw = sp.run(
            ["zbarimg", "-q", "--raw", "-"],
            input=capture(left),
            capture_output=True,
            timeout=4,
            check=True,
        )
        code = raw.stdout.rstrip()
        assert code.startswith(b"mellow-link-v1:")
        key("c")
        wait(
            "clipboard matches invitation",
            lambda: clipboard() == code,
        )
        assert b"x-kde-passwordManagerHint" in checked("wl-paste", "--list-types")
        assert (
            checked("wl-paste", "--no-newline", "--type", "x-kde-passwordManagerHint")
            == b"secret"
        )
        right.focus()
        key("l", value=">link this device")
        expect(right, "link this device")
        key("v")
        time.sleep(0.16)
        enter()
        checked("wl-copy", "--clear")
        expect(right, "check your relay")
        assert not (root / "db-2" / "paired.mellow.json").exists()
        enter()
        expect(right, "verify this device")
        def verification_digits():
            # Single-block OCR sometimes omits the large digits between
            # paragraphs on the longer direct-server confirmation card.
            for mode in ("11", "6"):
                found = re.search(
                    r"\b([0-9]{4})\s*([0-9]{4})\b", read(right, mode=mode)
                )
                if found:
                    return found

        digits = wait_for(verification_digits)
        verification = "".join(digits.groups()).encode()
        left.focus()
        key("l", value=">add a device")
        expect(left, "link another device")
        # Exercise both automatic progress and the manual fallback.
        if mixed:
            enter()
        expect(left, "approve linux device")
        paste(b"11111111" if verification != b"11111111" else b"00000000")
        expect(left, "try again")
        paste(verification)
        expect(left, "access approved")
        right.focus()
        key("l", value=">link this device")
        expect(right, "verify this device")
        if mixed:
            enter()
        wait("install second", lambda: (root / "db-2" / "paired.mellow.json").exists())
        time.sleep(0.25)
        left.focus()
        key("l", value=">add a device")
        expect(left, "access approved")
        if mixed:
            enter()
        else:
            wait(
                "automatic registration",
                lambda: all(
                    "accessapproved" not in read(left, mode=mode).replace(" ", "")
                    for mode in ("6", "11")
                ),
            )
        time.sleep(0.3)
        if mixed:
            default_engine(True)
        key("t", value=base + "/lake")
        left.title("Lake journal · Mellow Next")
        left.pixel(GECKO if mixed else BLUE)
        time.sleep(0.35)
        right.title(EMPTY)
        assert visits == {"/lake": 1}, visits
        rect = left.get()["rect"]
        # A keyboard-only seat opens Sync at the top left of the window.
        key("l", value=">sync")

        def upload():
            text = read(left, f"{rect['x'] + 16},17 330x71").replace(" ", "")
            return "serverresponded" in text and "lastupload" in text

        wait("relay response time", upload)
        checked("wtype", "-k", "Escape")
        if change_server:
            # Both installations trust the original raw key. Moving the
            # server alone must not replace it on either device.
            before = [(root / f"db-{i}" / "paired.mellow.json").read_bytes() for i in [1, 2]]
            checked(relay, "renew-direct", directory)
            update = checked(relay, "server-code", directory).strip()
            assert update.startswith(b"mellow-server-v1:")
            for peer in [left, right]:
                peer.focus()
                key("l", value=">update server key")
                expect(peer, "review server key")
                paste(update)
                expect(peer, "confirm server key change")
                enter()
                time.sleep(0.55)
            assert before == [(root / f"db-{i}" / "paired.mellow.json").read_bytes() for i in [1, 2]]
            assert visits == {"/lake": 1}
        right.focus()
        key("1")
        right.title("Lake journal · Mellow Next")
        right.pixel(GECKO if mixed else BLUE)
        assert visits == {"/lake": 2}, visits
        key("w")
        left.title(EMPTY)
        # A local navigation must stay on the original device, even after a
        # restart and another round trip through the linked profile.
        selection = root / "db-2" / "active-profile"

        def switch(target, link=None):
            key("l", value=f">switch to {target} tabs")
            if link:
                # The open confirmation keeps the window from reading the
                # link. The launcher still hears that it arrived.
                time.sleep(0.2)
                checked(
                    BIN / "mellow-desktop",
                    "--data",
                    root / "db-2",
                    "--preview",
                    base + link,
                )
                time.sleep(0.3)
                assert not visits[link] and right.get()["name"] != preview_title
            checked("wtype", "-s", "180", "-k", "Down", "-s", "120", "-k", "Return")
            marker = "local" if target == "local" else "linked"
            wait(
                "switch to " + target,
                lambda: selection.is_file() and selection.read_text() == marker,
            )
            time.sleep(0.35)

        right.focus()
        # The old profile ends with the link still unread. Only the launcher
        # knew about it, so the new profile has to open it.
        queued = "/lake?west"
        preview_title = "Preview · Mellow Next"
        switch("local", queued)
        right.title(preview_title)
        wait("the queued link", lambda: visits[queued] == 1)
        time.sleep(0.35)
        checked("wtype", "-s", "100", "-k", "Escape")
        right.title(EMPTY)
        key("t", shift=True)
        key("1")
        time.sleep(0.3)
        right.title(EMPTY)
        left.focus()
        key("1")
        time.sleep(0.3)
        left.title(EMPTY)
        assert visits.pop(queued) == 1 and visits == {"/lake": 2}, visits
        print(
            "A link that arrived before a profile switch opened once in Preview. Neither profile gained a tab."
        )
        right.focus()
        key("n", value="Trails")
        key("t", value=base + "/ridge")
        right.title("Marble Ridge · Mellow Next")
        right.pixel(PLUM)
        key("q")
        assert clients[1].wait(timeout=8) == 0
        start("keymap-restored", "wtype", "-k", "Escape", "-s", "3600000")
        time.sleep(0.25)
        clients[1] = launch(2)
        right = Window(clients[1])
        time.sleep(0.35)
        assert visits["/ridge"] == 1, visits
        right.focus()
        key("1")
        right.title("Marble Ridge · Mellow Next")
        right.pixel(PLUM)
        switch("synced")
        right.title(EMPTY)
        right.focus()
        key("1")
        time.sleep(0.24)
        right.title(EMPTY)
        left.focus()
        key("1")
        time.sleep(0.24)
        left.title(EMPTY)
        assert visits == {"/lake": 2, "/ridge": 2}, visits

        right.focus()

        def local_review():
            key("l", value=">copy local")
            expect(right, "copy local tabs")
            enter()
            expect(right, "review local tabs")
            expect(right, "marble ridge")
            expect(right, "trails")

        local_review()
        # Enter without a modifier must not approve a transfer.
        enter()
        expect(right, "review local tabs")
        checked("wtype", "-k", "BackSpace", "-s", "180")
        expect(right, "copy local tabs")
        checked("wtype", "-k", "Escape")
        local_review()
        key("Return")
        time.sleep(0.35)
        key("l", value=">copy local")
        expect(right, "no new local tabs")
        checked("wtype", "-k", "Escape")
        left.focus()
        key("l")
        checked("wtype", "-s", "180", "marble ridge")
        expect(left, "(local)")
        checked("wtype", "-k", "Escape")
        assert visits == {"/lake": 2, "/ridge": 2}, visits
        right.focus()
        key("1")
        right.title("Marble Ridge · Mellow Next")
        right.pixel(PLUM)
        key("w")
        right.title(EMPTY)
        # A closed copy must not affect its source or reappear on repeat.
        switch("local")
        key("1")
        right.title("Marble Ridge · Mellow Next")
        right.pixel(PLUM)
        switch("synced")
        right.title(EMPTY)
        key("l", value=">copy local")
        expect(right, "no new local tabs")
        checked("wtype", "-k", "Escape")
        assert visits == {"/lake": 2, "/ridge": 4}, visits
        left.focus()

        def next_row():
            checked(
                "wtype",
                "-s",
                "180",
                "-k",
                "Down",
                "-s",
                "120",
                "-k",
                "Return",
                "-s",
                "300",
            )

        assert checked(relay, "devices", db).count(b"Active") == 2
        key("l", value=">linked devices")
        time.sleep(0.7)
        next_row()
        # The safe default cancels the removal. Confirm on the next visit.
        enter()
        time.sleep(0.55)
        assert b"Revoked" not in checked(relay, "devices", db)
        next_row()
        next_row()
        wait(
            "removed second device",
            lambda: checked(relay, "devices", db).count(b"Revoked") == 1,
        )
        checked("wtype", "-s", "350", "-k", "Escape")
        key("t", value=base + "/lake")
        left.title("Lake journal · Mellow Next")
        left.pixel(GECKO if mixed else BLUE)
        right.focus()
        key("1")
        time.sleep(0.45)
        right.title(EMPTY)
        assert visits == {"/lake": 3, "/ridge": 4}, visits
        left.focus()
        key("l", value=">recovery code")
        expect(left, "create a recovery code")
        assert b"Recovery" not in checked(relay, "devices", db)
        enter()
        expect(left, "save your recovery code")
        saved = sp.run(
            ["zbarimg", "-q", "--raw", "-"],
            input=capture(left),
            capture_output=True,
            timeout=4,
            check=True,
        ).stdout.rstrip()
        assert saved.startswith(b"mellow-recovery-v1:")
        key("c")
        wait("copied the recovery code", lambda: clipboard() == saved)
        checked("wl-copy", "--clear")
        enter()
        time.sleep(0.35)
        assert b"Recovery" in checked(relay, "devices", db)
        for peer, client in zip([right, left], reversed(clients), strict=True):
            peer.focus()
            key("q")
            assert client.wait(timeout=8) == 0
        if change_server:
            checked(relay, "renew-direct", directory)
            update = checked(relay, "server-code", directory).strip()
        # Both paired browsers are gone. Use the one-time code on an
        # empty installation. The restored profile must not fetch a page.
        start("keymap-recover", "wtype", "-k", "Escape", "-s", "3600000")
        time.sleep(0.25)
        replacement = launch(3)
        new = Window(replacement, 2 * WIDTH)
        new.focus()
        key("l", value=">link this device")
        expect(new, "link this device")
        paste(saved)
        expect(new, "recover personal sync")
        if change_server:
            checked("wtype", "-k", "Escape")
            key("l", value=">update server key")
            expect(new, "review server key")
            paste(update)
            expect(new, "confirm server key change")
            enter()
            expect(new, "recover personal sync")
        assert not (root / "db-3" / "paired.mellow.json").exists()
        enter()
        wait(
            "recovered personal sync",
            lambda: (root / "db-3" / "paired.mellow.json").exists(),
        )
        time.sleep(0.55)
        assert b"Recovery" not in checked(relay, "devices", db)
        assert visits == {"/lake": 3, "/ridge": 4}, visits
        key("1")
        new.title("Lake journal · Mellow Next")
        new.pixel(GECKO if mixed else BLUE)
        key("q")
        assert replacement.wait(timeout=8) == 0
        print(
            "PASS Personal sync. QR approval, open on selection, remote close, reviewed copy of local tabs after restart, removal, key change and recovery from a fresh install."
        )


def exercise_links(left, right, send, base, visits, change, mixed):
    def point():
        left.focus()
        rect = left.get()["rect"]
        send(f"move {rect['x'] + 395} 110 {2 * WIDTH} {rect['height']}")

    def menu():
        point()
        send("right")
        time.sleep(0.27)

    def pick(n):
        checked("wtype", *(["-k", "Down", "-s", "60"] * n), "-k", "Return", "-s", "215")

    color = GECKO if mixed else BLUE
    key("t", value=base + "/links")
    left.title("Walks near the lake · Mellow Next")
    left.pixel(color, x=800)
    menu()
    pick(1)
    left.title("Walks near the lake · Mellow Next")
    right.title(EMPTY)
    assert visits == {"/links": 1}, visits
    right.focus()
    key("2")
    right.title("Lake journal · Mellow Next")
    right.pixel(color)
    assert visits["/lake"] == 1, visits
    key("w")
    time.sleep(0.25)
    print("A background link stayed unloaded until selected on the peer.")

    # Use the other engine for this one link. Its override must be present
    # in the initial open, not delivered after the first page request.
    has_both = bool(os.getenv("MELLOW_GECKO") or (BIN / "gecko/firefox").is_file())
    if has_both:
        menu()
        pick(2 if mixed else 3)
        left.title("Lake journal · Mellow Next")
        other = BLUE if mixed else GECKO
        left.pixel(other)
        assert visits["/lake"] == 2, visits
        right.focus()
        key("2")
        right.title("Lake journal · Mellow Next")
        right.pixel(other)
        assert visits["/lake"] == 3, visits
        key("w")
        time.sleep(0.24)
        left.focus()
        key("1")
        left.title("Walks near the lake · Mellow Next")
        left.pixel(color, x=800)
        print(
            "The explicit engine choice applied to the new tab. The source tab kept its original engine."
        )
    before = visits["/lake"]
    menu()
    pick(4 if has_both else 2)
    assert checked("wl-paste", "--no-newline") == (base + "/lake").encode()
    checked("wl-copy", "--clear")
    point()
    send("middle")
    time.sleep(0.4)
    left.title("Walks near the lake · Mellow Next")
    assert visits["/lake"] == before, visits
    key("2")
    left.title("Lake journal · Mellow Next")
    left.pixel(color)
    assert visits["/lake"] == before + 1, visits
    key("w")
    left.title("Walks near the lake · Mellow Next")
    print(
        "Only the destination address went to the clipboard. Middle-click created a tab without loading it."
    )
    key("l", value=base + "/moving-links")
    left.pixel(color, x=800)
    wait("moving links", lambda: visits["/moving-links"] == 1)
    time.sleep(0.48)
    menu()
    change.set()
    left.title("Evening walks · Mellow Next")
    time.sleep(0.22)
    pick(0)
    left.title("Page has focus · Mellow Next")
    key("2")
    time.sleep(0.26)
    left.title("Page has focus · Mellow Next")
    assert visits["/lake"] == before + 1, visits
    print("Changing the document address closed its old link menu.")


def exercise_fullscreen(
    left, right, send, base, visits, requests, clients, mixed, webkit, finish_video_frame,
):
    docked = mixed or webkit

    def tap(x):
        bounds = left.get()["rect"]
        send(f"move {bounds['x'] + x} 275 {2 * WIDTH} {bounds['height']}")
        send("press")
        send("release")

    def native(expected, *, width=WIDTH):
        def match():
            window = left.get()
            return (
                bool(window["fullscreen_mode"]) == expected
                and window["rect"]["width"] == (2 * WIDTH if expected else width)
            )

        wait(f"native full screen {expected}", match)

    def verify(*, local_title=True):
        if local_title:
            left.title("At the cinema · Mellow Next")
        native(True)
        # One pixel in the old sidebar and one well beyond the old window.
        left.pixel("f01e72", x=75, tolerance=7)
        left.pixel("12d4e5", x=2 * WIDTH - 90, tolerance=7)
        left.pixel("12d4e5", x=630, y=left.get()["rect"]["height"] - 84, tolerance=7)

    def split(title="Lookout"):
        left.title(title + " · Mellow Next")
        left.pixel("12d4e5", x=390, tolerance=7)
        left.pixel(PLUM, x=795)

    key("t", value=base + "/ridge")
    left.pixel(PLUM)
    key("t", value=base + "/lookout")
    left.pixel("12d4e5", tolerance=7)
    key("s", shift=True, value="ridge")
    split()
    if docked:
        # The video must also fill the strip occupied by a docked inspector.
        def inspector():
            x = left.get()["rect"]["x"] + 254
            ppm = checked("grim", "-g", f"{x},525 225x120", "-t", "ppm", "-")
            pixels = iter(ppm.split(b"\n", 3)[3])
            return sum(max(rgb) < 120 for rgb in zip(pixels, pixels, pixels)) > 220

        checked("wtype", "-s", "180", "-k", "F12")
        wait("inspector below the video", inspector)
    tap(390)
    verify()
    if finish_video_frame is not None:
        checked("wtype", "-k", "b")
        wait("fullscreen iframe started", lambda: requests["/fullscreen-frame/started"])
        verify()
        assert not requests["fullscreen-frame-timeout"], requests
    checked("wtype", "-k", "Escape")
    native(False)
    split()
    if docked:
        wait("inspector below the video after Esc", inspector)
    print("Esc restored the split and sidebar after video filled the display.")
    tap(390)
    verify()
    if finish_video_frame is not None:
        # The same load stays pending across Escape and the second entry.
        assert not requests["fullscreen-frame-timeout"], requests
        finish_video_frame.set()
        wait("fullscreen iframe loaded", lambda: requests["/fullscreen-frame/loaded"])
    tap(560)
    native(False)
    split()
    if docked:
        wait("inspector after leaving full screen", inspector)
        tap(390)
        verify()
        checked("wtype", "-k", "F12")
        native(False)
        split()
        wait("F12 restored the existing inspector", inspector)
    print("The page's exit control restored the original split.")
    checked("wtype", "-k", "F11")
    native(True)
    left.pixel(PLUM, x=WIDTH + 280)
    tap(370)
    verify()
    checked("wtype", "-k", "Escape")
    left.title("Lookout · Mellow Next")
    left.pixel(PLUM, x=WIDTH + 280)
    native(True)
    checked("wtype", "-k", "F11")
    native(False)
    split()
    right.title(EMPTY)
    assert visits == {"/lookout": 1, "/ridge": 1}, visits
    print(
        "An existing F11 session stayed full screen. Neither pane reloaded. The peer stayed on its start page."
    )
    key("r")
    split("Balcony")
    tap(390)
    verify()
    checked("wtype", "-k", "Escape")
    native(False)
    split("Balcony")
    right.title(EMPTY)
    assert visits == {"/lookout": 2, "/ridge": 1}, visits

    # Hand a link to the running browser as another app would, without
    # switching focus or giving the video a chance to exit on blur.
    tap(390)
    verify()
    checked(*clients[0].args, "--preview", base + "/entry")
    native(False)
    left.title("Preview · Mellow Next")
    left.pixel(GECKO if mixed else BLUE)
    checked("wtype", "-k", "Escape")
    split("Balcony")
    native(False)
    right.title(EMPTY)
    assert visits == {"/lookout": 2, "/ridge": 1, "/entry": 1}, visits
    print("An incoming link ended full screen. Dismissing Preview restored the split.")

    # Reopen the other client on a second virtual display. Giving it focus
    # on the first one would let the compositor dismiss full screen for us.
    close_window(right.pid)
    assert clients[1].wait(timeout=12) == 0
    wait("one full-width window", lambda: left.get()["rect"]["width"] == WIDTH * 2)
    left.focus()
    tap(390)
    verify()
    primary = os.environ.copy()
    remote = Path(primary["TMPDIR"]) / "r"
    remote.mkdir(mode=0o700)
    with headless_display(remote, WIDTH) as start:
        start("keyboard", "wtype", "-k", "Escape", "-s", "3600000")
        time.sleep(0.25)
        other = Window(start("peer-restored", *clients[1].args))
        other.focus()
        key("2")
        other.title("Balcony · Mellow Next")
        other.pixel("f01e72", x=390, tolerance=7)
        other.pixel(PLUM, x=795)
        assert visits == {"/lookout": 3, "/ridge": 2, "/entry": 1}, visits
        with patch.dict(os.environ, primary, clear=True):
            # The other client can publish its own title for the same URL.
            verify(local_title=False)
        key("1")
        key("l", value=base + "/lake")
        other.title("Lake journal · Mellow Next")
        other.pixel(GECKO if mixed else BLUE, x=795)
        with patch.dict(os.environ, primary, clear=True):
            # A hidden pane should wait until the video gives it room again.
            time.sleep(0.35)
            verify(local_title=False)
            assert visits["/lake"] == 1, visits
            checked("wtype", "-k", "Escape")
            native(False, width=WIDTH * 2)
            left.pixel(GECKO if mixed else BLUE, x=WIDTH + 280)
            assert visits["/lake"] == 2, visits
            tap(390)
            verify(local_title=False)
        key("2")
        key("l", value=base + "/summit")
        other.title("Lookout · Mellow Next")
        with patch.dict(os.environ, primary, clear=True):
            native(False, width=WIDTH * 2)
            left.title("Lookout · Mellow Next")
            left.pixel("12d4e5", x=390, tolerance=7)
            left.pixel(GECKO if mixed else BLUE, x=WIDTH + 280)
            assert visits["/summit"] == 2, visits
            tap(390)
            verify()
        key("w")
    native(False, width=WIDTH * 2)
    left.title(EMPTY)
    key("1")
    left.pixel(GECKO if mixed else BLUE)
    assert visits == {"/lookout": 3, "/ridge": 2, "/entry": 1, "/lake": 2, "/summit": 2}, visits
    print("A remote navigation and close each ended full screen. The other pane stayed loaded.")


def exercise_groups(left, right, send, base, visits, mixed, undo_on_peer, stale_move=False):
    rect = left.get()["rect"]
    color = GECKO if mixed else BLUE

    def point(x, y):
        send(f"move {rect['x'] + x} {y} {2 * WIDTH} {rect['height']}")

    def move_to(n):
        point(94, 139 + 36 * n)

    def tap(n, modifier=None):
        move_to(n)
        if modifier:
            held = sp.Popen(["wtype", "-M", modifier, "-s", "470", "-m", modifier])
            time.sleep(0.16)
        send("press")
        send("release")
        if modifier:
            assert held.wait(3) == 0
        time.sleep(0.22)

    def menu(n, index, value=None, shot=None):
        move_to(n)
        send("right")
        time.sleep(0.2)
        if shot and (folder := os.getenv("MELLOW_GROUP_SCREENS")):
            checked(
                "grim", "-g", f"{rect['x']},0 {WIDTH}x{rect['height']}",
                str(Path(folder) / f"{shot}.png"),
            )
        checked(
            "wtype", *(["-k", "Down", "-s", "50"] * index), "-k", "Return", "-s", "175"
        )
        if value:
            checked("wtype", "-d", "20", value, "-s", "50", "-k", "Return", "-s", "250")

    def drag(n, x, y, cancel=False):
        move_to(n)
        send("press")
        origin = 139 + 36 * n
        for i in range(1, 11):
            point(94 + (x - 94) * i // 10, origin + (y - origin) * i // 10)
        time.sleep(0.18)
        if cancel:
            checked("wtype", "-k", "Escape", "-s", "140")
        send("release")
        time.sleep(0.32)

    if stale_move:
        lake, ridge = "Lake journal · Mellow Next", "Marble Ridge · Mellow Next"

        def open_move_menu():
            # The active tab's menu, then "Move to…".
            checked(
                "wtype", "-s", "80", "-M", "shift", "-k", "F10", "-m", "shift", "-s", "100",
                *(["-k", "Down", "-s", "50"] * 4), "-k", "Return", "-s", "175",
            )

        def move_to_space(choose):
            open_move_menu()
            checked("wtype", "-k", "Down", "-s", "80", *(["-k", "Return"] if choose else []))

        def journal_first():
            # The open menu casts a shadow over the lower edge of the row.
            x = left.get()["rect"]["x"] + 26
            pixel = checked("grim", "-g", f"{x},139 1x1", "-t", "ppm", "-")[-3:]
            return all(abs(a - b) <= 12 for a, b in zip(pixel, ICON, strict=True))

        def highlight_move(up, nested):
            # Move up and Move down end the list, followed only by Outdent inside a folder.
            open_move_menu()
            checked(
                "wtype", "-k", "End", "-s", "80",
                *(["-k", "Up", "-s", "60"] * (int(up) + int(nested))),
            )

        def notice():
            # The top padding of the notice at the bottom of the left window.
            x = left.get()["rect"]["x"] + WIDTH // 2 - 40
            ppm = checked("grim", "-g", f"{x},{rect['height'] - 60} 80x6", "-t", "ppm", "-")
            return ppm.count(bytes.fromhex("222633")) >= 300

        def split_everywhere(y):
            for window in (left, right):
                window.pixel(color, x=380, y=y)
                window.pixel(PLUM, x=790, y=y)

        for path, title, shade in [("/lake", lake, color), ("/ridge", ridge, PLUM)]:
            key("t", value=base + path)
            left.title(title)
            left.pixel(shade)
        key("n", shift=True, value="Field notes")
        left.title(EMPTY)
        key("Page_Up", shift=True)
        left.title(ridge)
        wait("journal in the first row", lambda: left.has_site_icon(126, 26))
        key("1")
        left.title(lake)
        left.pixel(color, x=790)
        # The peer selects the journal first. That proves it has the rows
        # and changes nothing the open menu could notice.
        right.focus()
        rect = right.get()["rect"]
        tap(0)
        right.title(lake)
        left.focus()
        move_to_space(choose=False)
        assert not notice()
        right.focus()
        tap(1, "shift")
        menu(1, 0)
        # Sample below the open menu, as the pane swap further down does.
        split_everywhere(rect["height"] - 70)
        assert visits == {"/lake": 2, "/ridge": 2}, visits

        # The menu opened on an ordinary tab. Its Enter must not take the
        # journal out of a split this window never offered to break.
        left.focus()
        checked("wtype", "-s", "80", "-k", "Return")
        wait("refusal of the stale move", notice)
        time.sleep(0.6)
        split_everywhere(140)
        for window in (left, right):
            assert window.get()["name"] == lake

        # A menu opened on the split tab is a deliberate choice.
        wait("notice gone", lambda: not notice())
        move_to_space(choose=True)
        for window in (left, right):
            window.title(lake)
            window.pixel(color, x=380)
            window.pixel(color, x=790)
        wait("journal alone in the second Space", lambda: not left.has_site_icon(162, 26))
        assert left.has_site_icon(126, 26)
        assert not notice()
        assert visits == {"/lake": 2, "/ridge": 2}, visits
        print(
            "The open Move to menu left the new split intact. Reopening the menu let the tab move."
        )

        # Only the journal has the pink favicon. Start with it above a folder
        # containing one sibling, so each stale action would visibly swap them.
        right.focus()
        key("n", value="Trails")
        key("t", value=base + "/detour")
        right.title("Later address · Mellow Next")
        right.pixel(GREEN)
        drag(2, 94, 175)
        wait("journal above Trails", lambda: right.has_site_icon(126, 26))

        for up in (True, False):
            if not up:
                # The fresh Move up left the journal first inside Trails.
                right.focus()
                drag(1, 94, 126)
                wait("journal back above Trails", lambda: left.has_site_icon(126, 26))

            left.focus()
            highlight_move(up, nested=False)
            assert journal_first()
            right.focus()
            # Drop onto Trails to append, or above its first child to prepend.
            drag(0, 94, 175 if up else 198)
            before, after = (198, 162) if up else (162, 198)
            wait("journal inside Trails", lambda y=before: right.has_site_icon(y, 26))
            wait("peer move reached the open menu", lambda: not journal_first())

            left.focus()
            checked("wtype", "-s", "80", "-k", "Return")
            key("w")  # Stale Enter left the menu open. Ctrl+W must only dismiss it.
            wait("journal kept its new position", lambda y=before: left.has_site_icon(y, 26))
            left.title(lake)
            highlight_move(up, nested=True)
            checked("wtype", "-k", "Return")
            for window in (left, right):
                wait("fresh move in Trails", lambda w=window, y=after: w.has_site_icon(y, 26))
        assert visits == {"/lake": 2, "/ridge": 2, "/detour": 1}, visits
        return

    key("n", value="Trails")
    for path, title, shade in [
        ("/lake", "Lake journal", color),
        ("/ridge", "Marble Ridge", PLUM),
        ("/detour", "Later address", GREEN),
    ]:
        key("t", value=base + path)
        left.title(title + " · Mellow Next")
        left.pixel(shade)
    menu(0, 1, "Survey")
    wait("nested folder before the journal", lambda: left.has_site_icon(198, 26))
    tap(2, "ctrl")
    left.title("Later address · Mellow Next")
    drag(2, 94, 175)
    tap(1)
    wait("two selected tabs folded together", lambda: not left.has_site_icon(198, 26))
    tap(2)
    left.title("Marble Ridge · Mellow Next")
    tap(1)
    wait("nested tabs expanded", lambda: left.has_site_icon(198, 26))
    print(
        "A subfolder created from the folder menu accepted a noncontiguous selection in sidebar order."
    )
    tap(2, "shift")
    menu(2, 2, "Weekend")
    wait("all three tabs grouped", lambda: left.has_site_icon(234, 26))
    tap(0)
    wait("new folder at root", lambda: left.has_site_icon(198, 26))
    tap(2, "shift")
    menu(2, 3)
    checked(
        "wtype",
        "-k",
        "Down",
        "-s",
        "65",
        "-k",
        "Down",
        "-s",
        "65",
        "-k",
        "Return",
        "-s",
        "230",
    )
    wait("existing folder expanded", lambda: left.has_site_icon(198, 26))
    tap(0)
    wait(
        "all three tabs in the existing folder", lambda: not left.has_site_icon(198, 26)
    )
    tap(0)
    tap(2)
    left.title("Lake journal · Mellow Next")
    tap(3, "shift")
    menu(3, 0)
    left.pixel(color, x=380)
    left.pixel(GREEN, x=790)
    print(
        "A Shift range across folders made a new folder. Two selected siblings opened side by side."
    )
    drag(4, 845, 150, cancel=True)
    left.pixel(GREEN, x=790)
    drag(4, 395, rect["height"] - 65)
    left.pixel(color, x=380)
    left.pixel(GREEN, x=790)
    left.pixel(PLUM, x=380, y=rect["height"] - 70)
    right.title(EMPTY)
    assert visits == {"/lake": 1, "/ridge": 1, "/detour": 1}, visits
    right.focus()
    key("1")
    right.title("Lake journal · Mellow Next")
    right.pixel(color, x=380)
    right.pixel(GREEN, x=790)
    right.pixel(PLUM, x=380, y=rect["height"] - 70)
    print(
        "The lower edge split only the hovered pane. The peer loaded all three panes on selection."
    )
    left.focus()
    tap(2)
    checked("wtype", "-s", "150", "-d", "20", DRAFT)
    left.pixel(GREEN, x=380)
    tap(4, "shift")
    menu(4, 5)
    checked("wtype", "-k", "Return", "-s", "250")
    left.title("Lake journal · Mellow Next")
    right.title("Lake journal · Mellow Next")
    left.pixel(PLUM, x=380, y=rect["height"] - 70)
    menu(4, 5)
    checked("wtype", "-k", "Down", "-s", "75", "-k", "Return", "-s", "220")
    left.title(EMPTY)
    left.pixel(GREEN)
    right.title(EMPTY)
    assert visits == {"/lake": 2, "/ridge": 2, "/detour": 2}, visits
    if undo_on_peer:
        left, right = right, left
        left.focus()
        rect = left.get()["rect"]
    key("t", shift=True)
    left.title("Marble Ridge · Mellow Next")
    left.pixel(PLUM, x=380, y=rect["height"] - 70)
    left.pixel(color, x=380)
    left.pixel(GREEN, x=790)

    # A peer does not fetch icons for restored tabs. Wait for the New tab
    # row to move down by exactly three slots on the otherwise empty rail.
    def restored():
        origin = right.get()["rect"]["x"]
        ppm = checked("grim", "-g", f"{origin + 14},345 95x21", "-t", "ppm", "-")
        red = ppm[-95 * 21 * 3 :: 3]
        return max(red) - min(red) > 60

    wait("peer received restored rows", restored)
    right.title(EMPTY)
    assert visits == {"/lake": 3, "/ridge": 3, "/detour": 3}, visits
    right.focus()
    # The other device has already restored this selection. Undo here
    # must neither insert more tabs nor cause a network request.
    key("t", shift=True)
    time.sleep(0.35)
    assert right.get()["name"] == EMPTY
    assert restored()
    assert visits == {"/lake": 3, "/ridge": 3, "/detour": 3}, visits
    key("1")
    right.title("Lake journal · Mellow Next")
    right.pixel(color, x=380)
    right.pixel(GREEN, x=790)
    right.pixel(PLUM, x=380, y=rect["height"] - 70)
    assert visits == {"/lake": 4, "/ridge": 4, "/detour": 4}, visits
    key("2")
    right.title("Later address · Mellow Next")
    key("3")
    right.title("Marble Ridge · Mellow Next")
    print(
        "Cancel left the split intact. Closing three tabs kept the draft. One undo restored the nested split in both windows. The peer loaded it on selection."
    )

    # A and B share the left half, C occupies the right. Move B to the
    # right edge of A. Both devices must show A | B | C, with C unchanged.
    left.focus()
    key("1")
    left.title("Lake journal · Mellow Next")
    drag(4, 540, rect["height"] // 4)

    def pane_order(first, second):
        for window in (left, right):
            window.pixel(first, x=355, y=rect["height"] - 70)
            window.pixel(second, x=481, y=rect["height"] - 70)
            window.pixel(GREEN, x=790)

    def highlight_swap():
        checked(
            "wtype", "-s", "80", "-M", "shift", "-k", "F10", "-m", "shift", "-s", "100",
            *(["-k", "Down", "-s", "50"] * 8),
        )

    pane_order(color, PLUM)
    # B offers to swap with C. Leave that menu open while A swaps with B.
    right.focus()
    highlight_swap()
    left.focus()
    highlight_swap()
    checked("wtype", "-k", "Return")
    pane_order(PLUM, color)

    # B now neighbors A. Stale Enter must leave the menu open, so Ctrl+W
    # dismisses it without closing B. A fresh choice restores A | B | C.
    right.focus()
    checked("wtype", "-s", "80", "-k", "Return")
    key("w")
    right.title("Marble Ridge · Mellow Next")
    pane_order(PLUM, color)
    highlight_swap()
    checked("wtype", "-k", "Return")
    pane_order(color, PLUM)

    # Detach the inactive B on the left. It remains selected on the peer.
    left.focus()
    menu(4, 9, shot="remove-one")
    left.pixel(color, x=481)
    left.pixel(GREEN, x=790)
    right.title("Marble Ridge · Mellow Next")
    right.pixel(PLUM, x=306)
    right.pixel(PLUM, x=790)

    # Ridge stays available while the peer swaps the two panes under the open chooser.
    right.focus()
    key("1")
    right.title("Lake journal · Mellow Next")
    right.pixel(GREEN, x=790)
    key("s", shift=True)
    checked("wtype", "-s", "90", "-d", "20", "ridge")
    # Track the dimmed detour across the swap before submitting the choice.
    below = rect["height"] - 70
    right.pixel(GREEN, x=790, y=below, different=True)
    x = right.get()["rect"]["x"] + 790
    dimmed = checked("grim", "-g", f"{x},{below} 1x1", "-t", "ppm", "-")[-3:].hex()
    left.focus()
    highlight_swap()
    checked("wtype", "-k", "Return")
    left.pixel(GREEN, x=380)
    right.pixel(dimmed, x=380, y=below)
    right.focus()
    checked("wtype", "-s", "80", "-k", "Return")
    right.pixel("222633", x=WIDTH // 2, y=rect["height"] - 58)  # Refusal notice
    for window in (left, right):
        window.pixel(GREEN, x=380)
        window.pixel(color, x=850)

    # Reopening on the swapped layout lets the same query put Ridge beside Lake.
    key("s", shift=True, value="ridge")
    for window in (left, right):
        window.pixel(GREEN, x=380)
        window.pixel(color, x=650)
        window.pixel(PLUM, x=850)

    # Keep Ridge selected on the peer while removing the full three-way split.
    key("3")
    right.title("Marble Ridge · Mellow Next")
    left.focus()
    menu(4, 10)
    left.pixel(color, x=790)
    right.pixel(PLUM, x=790)
    assert visits == {"/lake": 4, "/ridge": 4, "/detour": 4}, visits
    print(
        "Both windows followed the pane move. Removing a tab from the split kept the other panes together. Removing the entire split kept all three pages loaded."
    )

    # A single close flattens only the branch that held Ridge. Undo on
    # either device must put it back under Lake without reopening the two
    # surviving pages or taking the other device away from its own pane.
    drag(3, 845, 150)
    left.pixel(GREEN, x=790)
    drag(4, 360, rect["height"] - 65)
    left.pixel(PLUM, x=380, y=rect["height"] - 70)
    right.focus()
    key("1")
    right.title("Lake journal · Mellow Next")
    right.pixel(PLUM, x=380, y=rect["height"] - 70)
    left.focus()
    key("3")
    left.title("Marble Ridge · Mellow Next")
    key("w")
    for window in (left, right):
        window.pixel(color, x=380, y=rect["height"] - 70)
        window.pixel(GREEN, x=790)
    undo, peer = (right, left) if undo_on_peer else (left, right)
    undo.focus()
    key("t", shift=True)
    undo.title("Marble Ridge · Mellow Next")
    undo.pixel(PLUM, x=380, y=rect["height"] - 70)
    undo.pixel(color, x=380)
    undo.pixel(GREEN, x=790)
    assert visits == {"/lake": 4, "/ridge": 5, "/detour": 4}, visits
    peer.focus()
    key("3")
    peer.title("Marble Ridge · Mellow Next")
    peer.pixel(PLUM, x=380, y=rect["height"] - 70)
    peer.pixel(color, x=380)
    peer.pixel(GREEN, x=790)
    assert visits == {"/lake": 4, "/ridge": 6, "/detour": 4}, visits
    print("Reopening a single closed pane restored its position without reloading its siblings.")

    # Both windows now have Ridge selected. Closing Ridge should leave
    # Lake visible beside the detour. The last close dissolves the pair.
    key("w")
    undo.title("Lake journal · Mellow Next")
    undo.pixel(color, x=380, y=rect["height"] - 70)
    undo.pixel(GREEN, x=790)
    undo.focus()
    key("2")
    undo.title("Later address · Mellow Next")
    peer.focus()
    key("2")
    peer.title("Later address · Mellow Next")
    key("w")
    undo.title("Lake journal · Mellow Next")
    undo.pixel(color, x=790)
    assert visits == {"/lake": 4, "/ridge": 6, "/detour": 4}, visits

    # A moved live tab stays focused. Both windows should show it as
    # the first tab of Field notes, without opening another copy.
    left.focus()
    key("1")
    left.title("Lake journal · Mellow Next")
    key("n", shift=True, value="Field notes")
    left.title(EMPTY)
    key("Page_Up", shift=True)
    left.title("Lake journal · Mellow Next")
    wait("journal in the third row", lambda: left.has_site_icon(198, 26))
    drag(2, 115, rect["height"] - 24)
    for window in (left, right):
        wait("journal in the new Space", lambda pane=window: pane.has_site_icon(126, 26))
        window.title("Lake journal · Mellow Next")
        window.pixel(color, x=790)
    right.focus()
    key("Page_Up", shift=True)
    right.title(EMPTY)
    key("Page_Down", shift=True)
    right.title("Lake journal · Mellow Next")
    right.pixel(color, x=790)
    assert visits == {"/lake": 4, "/ridge": 6, "/detour": 4}, visits


def at_comparison_zoom(visits, panes, width, height, tolerance=1):
    # The layout viewport can differ by a CSS pixel between engines.
    # Require each page to observe 125%, including the one with focus.
    target, tall = round(width / 1.25), round(height / 1.25)
    sizes = {}
    for path in visits.copy():
        match = re.fullmatch(r"/observe/(\d+)/viewport/(\d+)/(\d+)", path)
        if match:
            lane, w, h = map(int, match.groups())
            if abs(w - target) <= tolerance and abs(h - tall) <= tolerance:
                sizes[lane] = (w, h)
    return sizes if len(sizes) == panes else None


def zoom_comparison(visits, panes, width, height, capture):
    for _ in range(3):
        key("equal")
    w = (width - 239 - 6 * (panes - 1)) // panes
    wait("125% zoom in every pane", lambda: at_comparison_zoom(visits, panes, w, height - 40))
    time.sleep(0.3)
    capture("zoomed")


def check_nested_scroll(visits, panes=(0, 1)):
    # The lists have different content heights. Compare the final scroll
    # fractions after both engines have processed the wheel gesture.
    time.sleep(0.65)
    results = []
    observed = list(visits.copy())
    for pane in panes:
        prefix = f"/observe/{pane}/offset/"
        values = [
            tuple(int(n) for n in path.removeprefix(prefix).split("/"))
            for path in observed
            if path.startswith(prefix)
        ]
        results.append(max(values)[1])
    print("Nested scroll positions", [f"{n / 100:.2f}%" for n in results])
    assert (
        min(results) > 0 and max(results) < 10000 and max(results) - min(results) <= 15
    ), results
    return sum(results) / len(results)


def comparison_item(n):
    checked("wtype", "-s", "180", *(["-k", "Down", "-s", "60"] * n), "-k", "Return")


def choose_pair():
    key("e")
    if os.getenv("MELLOW_WEBKIT"):
        comparison_item(6)
        comparison_item(2)  # Chromium and Gecko
    else:
        comparison_item(5)


def check_fresh_comparison(visits, previous):
    # Count the new requests, not the initial signed-out pages from the
    # original tab or the previous comparison. Keep cookie values out of logs.
    def both_signed_out():
        return all(
            visits[path] == previous[path] + 1
            for path in ("/observe/0/signed-out", "/observe/1/signed-out")
        )

    wait_for(both_signed_out, 25)
    assert visits["/compare"] == previous["/compare"] + 2


def exercise_linked(left, right, send, base, visits, mixed, retry_pane=None, history=None):
    bounds = left.get()["rect"]
    height = bounds["height"]

    def capture(name):
        folder = os.getenv("MELLOW_COMPARISON_CAPTURE")
        if folder:
            checked(
                "grim",
                "-g",
                f"{bounds['x']},0 {WIDTH}x{height}",
                str(Path(folder) / f"{name}.png"),
            )

    def move(x, y):
        send(f"move {bounds['x'] + x} {y} {2 * WIDTH} {height}")

    def click(x, y):
        move(x, y)
        send("press")
        send("release")

    def both(label):
        wait(label, lambda: all(visits[f"/observe/{i}/{label}"] for i in [0, 1]))

    key("t", value=base + "/compare")
    left.pixel("1470d0", x=560, y=50)
    time.sleep(0.35)
    title = left.get()["name"]
    assert visits["/compare"] == 1
    if retry_pane:
        engines = [helper_binary(False), helper_binary(True)]
        initial = [renderer_children(left, binary) for binary in engines]
    choose_pair()
    time.sleep(0.32)
    capture("start")
    assert visits["/compare"] == 1
    comparison_item(2 if mixed else 1)
    left.title("Compare engines · Mellow Next")
    try:
        if history is not None:
            wait("both comparison requests", lambda: visits["/compare"] == 3)
            checked("wtype", "-s", "150", "-k", "Tab", "-k", "Down", "-s", "60")
            capture("loading")
            history.set()
        for x in (480, 840):
            left.pixel("1470d0", x=x, y=50)
        time.sleep(0.6)
        capture("open")
        if history is not None:
            # Loading-time keys must not stop input. One trusted click
            # creates a local history entry in each comparison pane.
            lead, other = int(mixed), int(not mixed)
            click(805 if mixed else 299, 117)
            both("click")
            time.sleep(0.25)
            capture("history")
            checked("wtype", "-M", "alt", "-k", "Left", "-m", "alt")
            wait("focused Back", lambda: visits[f"/observe/{lead}/back"])
            time.sleep(0.25)
            capture("after-back")
            click(51, 24)
            wait("sidebar Forward", lambda: visits[f"/observe/{lead}/forward"])
            time.sleep(0.2)
            capture("after-forward")
            for step in ("back", "forward"):
                assert visits[f"/observe/{lead}/{step}"] == 1, visits
                assert not visits[f"/observe/{other}/{step}"], visits
            # Select the other pane without giving the page a click. Its
            # own history is still at the second entry.
            click((398, 752)[other], height - 19)
            time.sleep(0.16)
            capture("selected")
            click(23, 24)
            wait("other pane went back", lambda: visits[f"/observe/{other}/back"] == 1)
            checked("wtype", "-s", "150", "-M", "alt", "-k", "Right", "-m", "alt")
            wait("other pane went forward", lambda: visits[f"/observe/{other}/forward"] == 1)
            key(str(lead + 1))
            click((232, 590)[lead] + 82, 674)
            checked("wtype", "-s", "100", "x")
            wait("test edit", lambda: visits[f"/observe/{lead}/typed"] == 1)
            click(23, 24)
            time.sleep(0.23)
            capture("leave")
            # Cancel is first and never moves either pane.
            comparison_item(0)
            assert all(visits[f"/observe/{i}/back"] == 1 for i in [0, 1])
            click(23, 24)
            time.sleep(0.16)
            comparison_item(1)
            wait("confirmed Back", lambda: visits[f"/observe/{lead}/back"] == 2)
            assert visits[f"/observe/{other}/back"] == 1
            assert visits["/compare"] == 3
            # The addresses now differ. Cancel must leave both pages alone.
            time.sleep(0.25)
            capture("diverged")
            click(90, 392)
            capture("return")
            comparison_item(0)
            assert visits["/compare"] == 3
            click(90, 392)
            comparison_item(1)
            both("signed-in")
            assert visits["/compare"] == 5
            time.sleep(0.3)
            capture("returned")
            # Resume explicitly. A click on the leader should once again
            # reach each pane's View ship button, including the offset one.
            click(90, 319)
            time.sleep(0.15)
            capture("relinked")
            click(805 if mixed else 299, 117)
            wait(
                "relinked click",
                lambda: all(visits[f"/observe/{i}/click"] == 2 for i in [0, 1]),
            )
            checked("wtype", "-k", "Escape", "-s", "160")
            comparison_item(1)
            left.title(title)
            previous = visits.copy()
            choose_pair()
            comparison_item(2 if mixed else 1)
            left.title("Compare engines · Mellow Next")
            check_fresh_comparison(visits, previous)
            checked("wtype", "-k", "Escape")
            left.title(title)
            right.focus()
            key("1")
            right.title(title)
            assert all(visits[f"/observe/{i}/click"] == 2 for i in [0, 1])
            print("Back and Forward moved only the focused comparison pane.")
            return
        # Arming is reversible and can never fall through to a real click.
        key("y", shift=True)
        time.sleep(0.18)
        capture("choosing")
        checked("wtype", "-s", "75", "-k", "Escape")
        time.sleep(0.18)
        left.title("Compare engines · Mellow Next")
        key("y", shift=True)
        time.sleep(0.15)
        click(733 if mixed else 376, 117)
        both("sample-insert")
        time.sleep(0.25)
        capture("sample")
        for i in [0, 1]:
            assert visits[f"/observe/{i}/sample-before"] == 1
            assert visits[f"/observe/{i}/sample-insert"] == 1
            for label in ["sample-click", "sample-focus", "unexpected"]:
                assert not visits[f"/observe/{i}/{label}"]
        if retry_pane:
            # Kill only the requested comparison process. Even when the
            # original tab uses the same engine, it must stay untouched.
            dead = int(retry_pane == "Gecko")
            live = 1 - dead
            before = [renderer_children(left, binary) for binary in engines]
            (target,) = before[dead] - initial[dead]
            (survivor,) = before[live] - initial[live]
            ready = [visits[f"/observe/{i}/ready"] for i in [0, 1]]
            with suspended(left, engines[dead], target) as fd:
                signal.pidfd_send_signal(fd, signal.SIGKILL)
            wait(
                "failed helper exited",
                lambda: target not in renderer_children(left, engines[dead]),
            )
            time.sleep(0.35)
            capture("stopped")
            right.title(EMPTY)
            assert visits["/compare"] == 3, visits
            click((409, 766)[dead], height // 2 - 12)
            wait("one replacement", lambda: visits["/compare"] == 4)
            for x in (480, 840):
                left.pixel("1470d0", x=x, y=50)
            time.sleep(0.45)
            capture("retried")
            assert renderer_children(left, engines[live]) == initial[live] | {survivor}
            (replacement,) = renderer_children(left, engines[dead]) - initial[dead]
            assert replacement != target
            for i in [0, 1]:
                assert visits[f"/observe/{i}/ready"] == ready[i] + (i == dead), visits
            # A retry cannot rearm input. A mismatched control works in
            # just one pane, until the user deliberately chooses a leader.
            click((232, 590)[live] + 181, 674)
            wait("independent action", lambda: visits[f"/observe/{live}/wrong"] == 1)
            time.sleep(0.22)
            assert not visits[f"/observe/{dead}/wrong"], visits
            click(520, 50)
            click(868, 50)
            click(90, 189 if mixed else 108)
            time.sleep(0.25)
            capture("relinked")
            click(805 if mixed else 299, 117)
            both("click")
            wait("surviving draft", lambda: visits[f"/observe/{live}/filled"] == 1)
            wait("fresh session", lambda: visits[f"/observe/{dead}/empty"] == 1)
            for i in [0, 1]:
                assert visits[f"/observe/{i}/click"] == 1, visits
            checked("wtype", "-s", "40", "-k", "Escape")
            time.sleep(0.2)
            comparison_item(1)
            left.title(title)
            left.pixel("1470d0", x=560, y=50)
            wait(
                "only original renderer",
                lambda: all(
                    renderer_children(left, binary) == initial[i]
                    for i, binary in enumerate(engines)
                ),
            )
            right.title(EMPTY)
            right.focus()
            key("1")
            right.pixel("1470d0", x=560, y=50)
            time.sleep(0.25)
            assert visits["/compare"] == 5, visits
            print(f"{retry_pane} retried independently, draft kept, relinked, peer unchanged")
            return
        # The differing button positions must light up in the captured
        # follower frame, with neither engine receiving input during review.
        key("d")
        reference = 840 if mixed else 480
        follower = 480 if mixed else 840
        left.pixel("1470d0", x=reference, y=50)
        left.pixel("373737", x=follower, y=50)
        left.pixel("ffa242", x=300 if mixed else 655, y=117)
        capture("highlights")
        click(805 if mixed else 299, 117)
        checked("wtype", "-k", "Tab", "-k", "space")
        left.pixel("1470d0", x=follower, y=50)
        capture("originals")
        key("1" if mixed else "2")
        checked("wtype", "-s", "75", "-k", "space")
        left.pixel("373737", x=reference, y=50)
        left.pixel("1470d0", x=follower, y=50)
        capture("reference")
        move(130, 84)
        assert not any(path.endswith(("/hover", "/click")) for path in visits), visits
        checked("wtype", "-k", "Escape")
        left.pixel("1470d0", x=reference, y=50)
        left.title("Compare engines · Mellow Next")
        print("Pixel highlights followed the reference. The live pages received no input.")
        # Both views must paint the new viewport and return to the original
        # size before the normal hover and click sequence can resume.
        checked("wtype", "-k", "F11")
        both("wide")
        left.pixel("1470d0", x=WIDTH + 180, y=50)
        checked("wtype", "-k", "F11")
        both("narrow")
        wait("comparison width", lambda: left.get()["rect"]["width"] == WIDTH)
        time.sleep(0.25)
        assert visits["/compare"] == 3, visits
        if mixed:
            zoom_comparison(visits, 2, WIDTH, height, capture)
        else:
            for label, dimensions in (("phone", "390/844"), ("landscape", "844/390")):
                key("m", shift=True)
                both("viewport/" + dimensions)
                time.sleep(0.35)
                capture(label)
            # The wide viewports stack. A click above the first page
            # must not reach it, even inside the same layout cell.
            click(370, 10)
            time.sleep(0.2)
            assert not any(path.endswith("/click") for path in visits), visits
        button = 805 if mixed else 370
        x = 590 if mixed else 232
        move(button, 117 if mixed else 65)
        both("hover")
        send("press")
        send("release")
        both("click")
        time.sleep(0.2)
        if not mixed:
            both("clicked-at/844/390")
            for dimensions in ("768/1024", "1280/800", "1440/900"):
                key("m", shift=True)
                both("viewport/" + dimensions)
                time.sleep(0.25)
            capture("desktop")
            # Switch back to Fit pane before dragging in the other engine.
            key("m", shift=True)
            left.pixel("1470d0", x=480, y=50)
            left.pixel("1470d0", x=840, y=50)
            time.sleep(0.35)
            assert visits["/compare"] == 3, visits
            print("Both pages followed five viewport sizes. Clicks in the margins sent no input.")
        # A pane caption can switch the leader without sending a page click.
        if mixed:
            click(72, 110)
        else:
            click(805, height - 20)
        x = 232 if mixed else 590
        mixed = not mixed
        time.sleep(0.18)
        move(x + 54, 276)
        send("press")
        move(x + 230, 276)
        send("release")
        both("drag")
        move(x + 160, 499)
        send("wheel 3")
        both("scroll")
        down = check_nested_scroll(visits)
        send("wheel -1")
        assert check_nested_scroll(visits) < down
        capture("after")
        for lane in (0, 1):
            for kind in ("click", "drag"):
                assert visits[f"/observe/{lane}/{kind}"] == 1, visits
        click(x + 181, 674)
        time.sleep(0.4)
        capture("mismatch")
        assert not any("wrong" in path for path in visits), visits
        # The ring belongs to the action point in the leading pane.
        # Its position must not follow the cursor while input is paused.
        move(105, 50)
        left.pixel("ffa242", x=x + 181, y=661)
        # Reviewing a mismatch must not enable a paused control, clear
        # the mismatch or change the current input leader.
        key("d")
        left.pixel("373737", x=480 if mixed else 840, y=50)
        click(x + 181, 674)
        checked("wtype", "-s", "75", "-k", "Escape")
        time.sleep(0.18)
        left.title("Compare engines · Mellow Next")
        left.pixel("ffa242", x=x + 181, y=661)
        # A hover mismatch must hold even a slightly delayed click until
        # the user explicitly chooses to work separately. The caption of
        # the other pane cannot implicitly authorize a retry either.
        click(305 if mixed else 805, height - 20)
        key("1" if mixed else "2")
        time.sleep(0.1)
        click(x + 181, 674)
        time.sleep(0.1)
        assert not any("wrong" in path for path in visits), visits
        click(95, 335)
        time.sleep(0.1)
        click(x + 181, 674)
        wait("manual action", lambda: visits[f"/observe/{int(mixed)}/wrong"] == 1)
        time.sleep(0.3)
        assert not visits[f"/observe/{int(not mixed)}/wrong"], visits
        click(x + 82, 674)
        checked("wtype", "-s", "130", "x")
        wait("local test field", lambda: visits[f"/observe/{int(mixed)}/typed"] == 1)
        time.sleep(0.25)
        assert not visits[f"/observe/{int(not mixed)}/typed"], visits
        checked("wtype", "-s", "40", "-k", "Escape")
        time.sleep(0.2)
        capture("discard")
        comparison_item(1)
        left.title(title)
        left.pixel("1470d0", x=560, y=50)
        right.focus()
        key("1")
        right.pixel("1470d0", x=560, y=50)
        time.sleep(0.25)
        assert visits["/compare"] == 4, visits
        assert not any("click" in path and n > 1 for path, n in visits.items())
        # Exercise the practice page exactly as it is served to a device.
        # The Pass button is deliberately offset in Gecko.
        left.focus()
        key("t", value=base + "/trail")
        wait(
            "trail loaded",
            lambda: sum(visits[f"/observe/{i}/trailready"] for i in [0, 1]) == 1,
        )
        time.sleep(0.35)
        choose_pair()
        time.sleep(0.2)
        comparison_item(2 if mixed else 1)
        left.title("Compare engines · Mellow Next")
        both("trailready")
        wait(
            "both trial panes",
            lambda: sum(visits[f"/observe/{i}/trailready"] for i in [0, 1]) == 3,
        )
        time.sleep(0.45)
        capture("trail")
        move(775 if mixed else 383, 195)
        both("trailhover")
        send("press")
        send("release")
        both("trailclick")
        time.sleep(0.3)
        capture("pass")
        x = 585 if mixed else 232
        click(x + 144, 358)
        both("traillight")
        time.sleep(0.3)
        capture("light")

        def stop_in_view(pane):
            prefix = f"/observe/{pane}/trailpos/"
            return max(
                tuple(map(int, path.removeprefix(prefix).split("/")))
                for path in visits.copy()
                if path.startswith(prefix)
            )

        # Reach the practice list through the page, then use a real wheel
        # gesture in it. The first five stops are taller in Gecko.
        move(x + 170, 432)
        send("wheel 7")
        time.sleep(0.9)
        capture("trail-view")
        marker = stop_in_view(int(mixed))[1] + 7
        assert 90 < marker < 640, marker
        move(x + 170, marker)
        time.sleep(0.15)
        send("wheel 4")
        time.sleep(0.9)
        capture("trail-anchor")
        positions = [stop_in_view(i) for i in [0, 1]]
        print("Trail markers", positions)
        assert all(0 < values[3] < 1000 for values in positions)
        assert abs(positions[0][2] - positions[1][2]) <= 35
        assert abs(positions[0][3] - positions[1][3]) >= 15
        if mixed:
            for dimensions in ("390/844", "844/390"):
                key("m", shift=True)
                both("retained/" + dimensions)
                time.sleep(0.35)
                capture("trail-" + dimensions.replace("/", "x"))
        assert not any(path.endswith("/badsize") for path in visits)
        assert all(visits[f"/observe/{i}/trailclick"] == 1 for i in [0, 1])
    except Exception:
        capture("error")
        print(visits)
        raise
    print(
        "Two local engines followed a hover, click, route change, drag and nested scroll."
    )
    print(
        "Different controls paused both panes. The peer opened only the original tab."
    )


def exercise_multi(left, right, send, base, visits, mixed, four):
    route = "/case/compare" if four else "/compare"
    lanes = list(range(4 if four else 3))
    bounds = left.get()["rect"]
    width, height = bounds["width"], bounds["height"]

    def capture(name):
        if folder := os.getenv("MELLOW_COMPARISON_CAPTURE"):
            checked(
                "grim",
                "-g",
                f"{bounds['x']},0 {width}x{height}",
                str(Path(folder) / f"{name}.png"),
            )

    def move(x, y):
        send(f"move {bounds['x'] + x} {y} {2 * width} {height}")

    def click(x, y):
        move(x, y)
        send("press")
        send("release")

    def observed(label, lanes):
        wait(label, lambda: all(visits[f"/observe/{i}/{label}"] for i in lanes))

    def open_comparison(selection, lead):
        key("e")
        comparison_item(6)
        time.sleep(0.18)
        capture("engines")
        comparison_item(selection)
        time.sleep(0.18)
        capture("leader")
        comparison_item(lead)
        left.title("Compare engines · Mellow Next")

    def back_during_scroll():
        # Chromium leads. Every page is at the entry its one click added.
        def count(label):
            return [visits[f"/observe/{i}/{label}"] for i in lanes]

        def wheel(steps, targets):
            expected = [n + (i in targets) for i, n in enumerate(count("wheel"))]
            move(402, 492)
            sent = time.monotonic()
            send(f"wheel {steps}")
            wait("wheel delivery", lambda: all(a >= b for a, b in zip(count("wheel"), expected)))
            return sent, expected

        # The shell aligns the lists 240 ms after a wheel. Go back before that.
        sent, wheels = wheel(1, lanes)
        checked("wtype", "-M", "alt", "-k", "Left", "-m", "alt")
        wait("Chromium went back", lambda: count("back")[0])
        print(f"Back arrived {1000 * (time.monotonic() - sent):.0f} ms after the linked wheel.")
        time.sleep(0.7)
        assert count("back") == [1, 0, 0] and count("wheel") == wheels, visits
        # The addresses differ, so this row must not link the panes yet.
        # The next wheel belongs to Chromium alone.
        scrolls = count("scroll")
        click(90, 108)
        time.sleep(0.3)
        _, wheels = wheel(-1, [0])
        time.sleep(0.7)
        assert count("wheel") == wheels, visits
        assert count("scroll")[0] > scrolls[0] and count("scroll")[1:] == scrolls[1:], visits
        checked("wtype", "-M", "alt", "-k", "Right", "-m", "alt")
        wait("Chromium went forward", lambda: count("forward")[0])
        time.sleep(0.4)
        # Linking again must neither replay a wheel nor finish an old alignment.
        scrolls = count("scroll")
        click(90, 108)
        time.sleep(0.7)
        capture("relinked")
        assert count("wheel") == wheels and count("scroll") == scrolls, visits
        _, wheels = wheel(1, lanes)
        check_nested_scroll(visits, lanes)
        assert count("wheel") == wheels, visits
        assert count("back") == count("forward") == [1, 0, 0], visits
        assert count("click") == count("drag") == [1, 1, 1], visits
        print("Back during a linked scroll moved one pane. Linking again repeated no input.")

    try:
        # Change a real tab to WebKit before starting the private sessions.
        key("t", value=base + route)
        left.pixel("1470d0", x=560, y=50)
        observed("ready", [int(mixed)])
        key("e")
        comparison_item(3)
        observed("ready", [2])
        time.sleep(0.4)
        title = left.get()["name"]
        assert visits[route] == 2, visits
        capture("switched")
        previous = [visits[f"/observe/{i}/ready"] for i in lanes]
        open_comparison(1, len(lanes))
        for lane in lanes:
            left.pixel("1470d0", x=480 + lane * 390, y=50)
        wait(
            "all comparison engines",
            lambda: all(visits[f"/observe/{i}/ready"] > previous[i] for i in lanes),
        )
        time.sleep(0.55)
        capture("together")
        zoom_comparison(visits, len(lanes), width, height, capture)
        assert visits[route] == 2 + len(lanes), visits
        # The Ladybird snapshot also supports -moz-appearance and puts
        # the same button on the right, like Gecko.
        move(1670 if four else 1110, 118)
        observed("hover", lanes)
        send("press")
        send("release")
        observed("click", lanes)
        time.sleep(0.3)
        # Exercise caption and keyboard switching while the pages are live.
        if four:
            click(406, height - 20)
        else:
            key("1")
        time.sleep(0.15)
        move(315, 276)
        send("press")
        move(526, 276)
        send("release")
        observed("drag", lanes)
        move(402, 492)
        send("wheel 3")
        observed("scroll", lanes)
        down = check_nested_scroll(visits, lanes)
        send("wheel -1")
        assert check_nested_scroll(visits, lanes) < down
        capture("matched")
        for lane in lanes:
            for kind in ("click", "drag"):
                assert visits[f"/observe/{lane}/{kind}"] == 1, visits
        if not four:
            back_during_scroll()
        click(435, 674)
        time.sleep(0.4)
        left.pixel("ffa242", x=435, y=661)
        capture("mismatch")
        assert not any("wrong" in path for path in visits), visits
        checked("wtype", "-k", "Escape")
        left.title(title)
        # The selected pair must exclude Chromium and keep the original page.
        previous = [visits[f"/observe/{i}/ready"] for i in lanes]
        open_comparison(11 if four else 4, 2)
        wait("selected pair", lambda: visits[route] == 4 + len(lanes))
        for x in (740, 1280):
            left.pixel("1470d0", x=x, y=50)
        time.sleep(0.5)
        selected = [0, 0, 1, 1] if four else [0, 1, 1]
        assert [visits[f"/observe/{i}/ready"] - previous[i] for i in lanes] == selected
        capture("pair")
        if four:
            # Exercise the new adapter without either Chromium or Gecko.
            # Both comparisons are independent of the original WebKit tab.
            click(1525, 118)
            wait(
                "Ladybird and WebKit linked",
                lambda: all(visits[f"/observe/{i}/click"] == 2 for i in [2, 3]),
            )
            time.sleep(0.35)
            click(1440, 674)
            time.sleep(0.4)
            assert not any("wrong" in path for path in visits), visits
            assert all(visits[f"/observe/{i}/click"] == 1 for i in [0, 1])
            capture("pair-mismatch")
        checked("wtype", "-k", "Escape")
        left.title(title)
        right.focus()
        key("1")
        right.pixel("1470d0", x=560, y=50)
        wait(
            "only the original tab synced",
            lambda: visits["/observe/2/ready"] == previous[2] + 2,
        )
        assert visits[route] == 5 + len(lanes), visits
    except Exception:
        capture("error")
        print(visits)
        raise
    lead = "Ladybird" if four else "WebKit"
    print(f"{lead} led {len(lanes)} engines through hover, click, navigation, drag and scroll.")
    print("Only the chosen pair loaded. The peer received only the original tab.")


def shell_environment(base, ladybird):
    shell = os.environ.copy()
    if ladybird:
        shell["MELLOW_LADYBIRD_SITE_PORT"] = base.rsplit(":", 1)[1]
    return shell


def exercise_ubo_picker(window, send, base, visits):
    # Match the 720x900 viewport in host/tests/web.rs::apply_picker. The
    # right pane ends seven pixels inside the window, below the same inset.
    rect = window.get()["rect"]
    right = rect["width"] - 7 - 720
    origin = rect["x"] + right

    def move(x, y):
        send(f"move {origin + x} {7 + y} {2 * rect['width']} {rect['height']}")

    def click(x, y):
        move(x, y)
        send("press")
        send("release")

    def grab(x, y, w, h):
        geometry = f"{origin + x},{7 + y} {w}x{h}"
        return checked("grim", "-g", geometry, "-t", "ppm", "-").split(b"\n", 3)[3]

    # Different loopback hosts keep the cosmetic rule local to its site.
    key("t", value=base + "/picker")
    window.title("Picker target · Mellow Next")
    key("t", value=base.replace("127.0.0.1", "localhost") + "/neighbor")
    window.title("Neighbor · Mellow Next")
    key("s", shift=True, value="Picker target")
    window.pixel(PLUM, x=650)
    window.pixel("d06a10", x=320, y=117)
    window.pixel("d06a10", x=right + 85, y=117)
    click(400, 200)
    window.title("Picker target · Mellow Next")

    def neighbor():
        return grab(-710, 15, 690, 870)

    before = neighbor()

    def tools():
        # Both compact and expanded popups have the same five icons.
        red = grab(460, 260, 260, 140)[::3]
        for y in range(140):
            row = red[y * 260:(y + 1) * 260]
            if row[10] > 160 and all(
                min(row[x - 10:x + 11]) < 70 for x in (33, 83, 134, 185, 235)
            ):
                return 260 + y

    key("t", value="> open ublock origin")
    y = wait_for(tools, seconds=15)
    assert neighbor() == before
    click(543, y)

    # The dimmed picker can paint before it starts accepting motion.
    x = 100

    def highlighted():
        nonlocal x
        x = 100 if x == 180 else x + 1
        move(x, 100)
        corner = grab(15, 20, 1, 1)
        return 50 < corner[2] < 170 and corner[0] < 30 and grab(85, 110, 1, 1)[0] > 125

    wait("picker highlight", highlighted)
    assert neighbor() == before
    click(116, 110)
    wait(
        "Create button",
        lambda: grab(340, 740, 1, 1)[0] > 230 and grab(654, 824, 1, 1)[0] < 80,
    )
    click(682, 832)
    window.title("Target hidden · Mellow Next")
    window.pixel("1470d0", x=right + 85, y=117)
    assert neighbor() == before
    assert visits["/neighbor"] == visits["/picker"] == 1, visits
    print("The uBlock Origin picker hid the selected element. The other pane stayed unchanged.")


def exercise_pointer(
    root, mixed, links=False, fullscreen=False, groups=False, undo_on_peer=False, linked=False,
    stale_move=False, picker=False,
    three=False, four=False, webkit=False, ladybird=False, retry_pane=None, history=False,
):
    width = 1820 if four else 1430 if three else WIDTH
    # Default sidebar, two panes, divider and outer inset.
    if picker:
        width = 232 + 2 * 720 + 6 + 7
    binary = ROOT / "target/debug/examples/smoke-pointer"
    if not binary.is_file():
        raise SystemExit(
            "Build the pointer with cargo build -p mellow-wayland --example smoke-pointer."
        )
    change = Event()
    gate = Event() if history else None
    finish_video_frame = Event() if fullscreen and not (webkit or ladybird) else None
    server = (
        partial(movie_site, players=2, finish_video_frame=finish_video_frame)
        if fullscreen else partial(site, slow_comparison=gate, comparison_sessions=history)
    )
    with (
        server(leave_page=change, webkit=webkit) as (base, visits, requests),
        private_display(root, 2, width, height=914 if picker else 760) as (start, db),
    ):
        pointer = start("pointer", binary, root, stdin=sp.PIPE)
        wait(
            "pointer seat",
            lambda: pointer.poll() is not None or has_pointer(),
        )
        assert pointer.poll() is None

        def send(action):
            pointer.stdin.write((action + "\n").encode())
            pointer.stdin.flush()
            time.sleep(0.045)

        def drag(window, source, target=None):
            window.focus()
            bounds = window.get()["rect"]

            def point(y):
                send(f"move {bounds['x'] + 77} {y} {2 * WIDTH} {bounds['height']}")

            point(source)
            send("press")
            if target is not None:
                for step in range(1, 9):
                    point(source + (target - source) * step // 8)
                time.sleep(0.12)
            send("release")
            time.sleep(0.18)

        clients = []
        shell = shell_environment(base, ladybird)
        for i in (1, 2):
            process = start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
                env=shell if i == 1 else None,
            )
            wait("window layout", lambda count=i: len(windows(APP_ID)) == count)
            clients.append(process)
        left, right = (Window(client, width) for client in clients)
        time.sleep(0.35)
        left.focus()
        if picker:
            default_engine(True)
            return exercise_ubo_picker(left, send, base, visits)
        if mixed or webkit:
            default_engine(mixed, webkit=webkit)
        if three or four:
            return exercise_multi(left, right, send, base, visits, mixed, four)
        if linked or retry_pane or history:
            return exercise_linked(left, right, send, base, visits, mixed, retry_pane, gate)
        if groups:
            return exercise_groups(
                left, right, send, base, visits, mixed, undo_on_peer, stale_move
            )
        if fullscreen:
            exercise_fullscreen(
                left, right, send, base, visits, requests, clients, mixed, webkit, finish_video_frame,
            )
            if ladybird:
                binary = Path(shell["MELLOW_LADYBIRD"]).resolve()
                assert len(renderer_children(clients[0], binary)) == 1
                assert not renderer_children(clients[1], binary)
            return
        if links:
            return exercise_links(left, right, send, base, visits, change, mixed)
        key("n", value="Trails")
        time.sleep(0.3)
        key("t", value=base + "/lake")
        left.title("Lake journal · Mellow Next")
        left.pixel(GECKO if mixed else BLUE)
        wait("journal in the second row", lambda: left.has_site_icon(162, 26))
        key("t", value=base + "/ridge")
        left.title("Marble Ridge · Mellow Next")
        left.pixel(PLUM)
        drag(left, 175)
        left.title("Lake journal · Mellow Next")
        checked("wtype", "-d", "20", DRAFT)
        left.pixel(GREEN)
        # From top to bottom, the folder, the journal and the ridge. Drop
        # on the folder body, then collapse it only in the first window.
        drag(left, 211, 139)
        wait("ridge nested before journal", lambda: left.has_site_icon(198, 26))
        drag(left, 139)
        wait("local folder collapsed", lambda: left.has_site_icon(162, 26))
        right.title(EMPTY)
        assert visits == {"/lake": 1, "/ridge": 1}, visits
        right.focus()
        key("1")
        right.title("Marble Ridge · Mellow Next")
        right.pixel(PLUM)
        # On the second device, keep the folder open. Move the still
        # unloaded journal from below the child to above the folder.
        drag(right, 211, 126)
        wait("journal moved over folder", lambda: left.has_site_icon(126, 26))
        left.title("Lake journal · Mellow Next")
        left.pixel(GREEN)
        right.title("Marble Ridge · Mellow Next")
        assert visits == {"/lake": 1, "/ridge": 2}, visits
        print(
            "Dragging into a folder, folding locally and moving above it from the peer kept the draft."
        )
        print("Only selecting the child made a request on the other device.")


def exercise_sidebar_timing(root, mixed):
    with (
        site() as (base, visits, _),
        browser_display(root, 2, WIDTH, 760, rtt_ms=40, direct_tls=True) as (start, db, _),
    ):
        peers = []
        for i in (1, 2):
            process = start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )
            wait("window layout", lambda expected=i: len(windows(APP_ID)) == expected)
            peers.append(process)
        left, right = map(Window, peers)
        time.sleep(0.35)
        left.focus()
        if mixed:
            default_engine(True)
        color = GECKO if mixed else BLUE
        key("t", value=base + "/lake")
        left.title("Lake journal · Mellow Next")
        left.pixel(color)
        time.sleep(0.5)
        right.focus()
        key("1")
        right.title("Lake journal · Mellow Next")
        right.pixel(color)

        def check(peer):
            peer.focus()
            key("t", value="> check sync timing")
            time.sleep(0.25)

        def press(name):
            checked("wtype", "-k", name, "-s", "280")

        def read(peer, name, region=None):
            r = peer.get()["rect"]
            raw = checked(
                "grim", "-s", "2", "-g", region or f"{r['x']},{r['y']} {WIDTH}x760", "-"
            )
            if folder := os.getenv("MELLOW_TIMING_SCREENS"):
                (Path(folder) / f"{name}.png").write_bytes(raw)
            out = sp.run(
                ["tesseract", "stdin", "stdout", "--psm", "11"],
                input=raw,
                capture_output=True,
                timeout=6,
                check=True,
            )
            return " ".join(out.stdout.decode().lower().split())

        def expect(peer, name, pattern):
            def find():
                words = read(peer, name)
                return re.search(pattern, words)
            wait(name, find)

        def rename(peer, title):
            peer.focus()
            checked(
                "wtype", "-s", "150", "-k", "F2", "-s", "170",
                "-d", "20", title, "-s", "90", "-k", "Return",
            )
            for client in (left, right):
                client.title(title + " · Mellow Next")

        def drawn(peer, title):
            # Crop the first sidebar row. Window title and the address bar
            # can already show the new name while that row is still old.
            r = peer.get()["rect"]
            region = f"{r['x'] + 40},{r['y'] + 118} 149x44"
            needle = re.sub(r"[^a-z]", "", title.lower())
            wait(
                title,
                lambda: needle in re.sub(r"[^a-z]", "", read(peer, title, region)),
            )

        for peer in (left, right):
            check(peer)
            expect(peer, "start", r"start 2.minute check")
            press("Return")
            expect(peer, "active", r"sync check")
        for sender, name in [(left, "Sand martin"), (right, "Cape robin")]:
            rename(sender, name)
            drawn(right if sender is left else left, name)
            check(sender)
            expect(sender, "result", r"1\s*of\s*1\s*replied.*slowest\s*[0-9]+\s*ms")
            press("Escape")
        print("Both devices measured a reply after an edit on a direct TLS connection.")

        def copy_report():
            left.focus()
            press("Down")
            press("Return")
            report = checked("wl-paste", "--no-newline").decode()
            rows = [r.split("\t") for r in report.splitlines() if re.match(r"[0-9]+\t", r)]
            assert all(t not in report for t in (base, "Oystercatcher", "Sand martin", "Cape robin"))
            return rows

        # The observer's Finder covers the sidebar. The revision is applied
        # but cannot be reported until the sidebar can draw again.
        right.focus()
        key("t")
        rename(left, "Oystercatcher")
        check(left)
        expect(left, "pending", r"0\s*of\s*1\s*replied")
        pending = copy_report()
        assert len(pending) == 2 and pending[-1][1:] == ["0", "—", "—", "1", "1"], pending
        check(left)
        right.focus()
        press("Escape")
        expect(left, "slow", r"1\s*of\s*1\s*replied.*slowest\s*[0-9]{4,}\s*ms")
        rows = copy_report()
        assert len(rows) == 2 and int(rows[-1][2]) >= 1000, rows
        assert all(r[1] == "1" and r[3] == f"V1 {r[2]}" and r[4:] == ["1", "0"] for r in rows), rows
        assert pending[0] == rows[0] and pending[1][0] == rows[1][0]
        print("The report marked the missing reply, then showed its time on the same revision.")
        check(left)
        press("Return")
        rename(right, "Ringed plover")
        check(right)
        expect(right, "stopped", r"no other devices in the check")
        assert visits == {"/lake": 2}, visits
        print("A covered sidebar deferred its reply. A stopped check sent none.")


def exercise_offline(root, mixed):
    with (
        site() as (base, visits, _),
        private_display(root, 2, WIDTH) as (start, db),
    ):
        peers = []
        for i in (1, 2):
            process = start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )
            wait("window layout", lambda expected=i: len(windows(APP_ID)) == expected)
            peers.append(process)
        left, right = map(Window, peers)
        time.sleep(0.35)
        left.focus()
        if mixed:
            default_engine(True)
        color = GECKO if mixed else BLUE
        key("t", value=base + "/lake")
        left.title("Lake journal · Mellow Next")
        left.pixel(color)
        time.sleep(0.3)
        right.focus()
        key("1")
        right.title("Lake journal · Mellow Next")
        right.pixel(color)
        assert visits == {"/lake": 2}, visits

        left.focus()
        key("t", value="> work offline")
        time.sleep(0.35)
        key("l", value=base + "/ridge")
        left.title("Marble Ridge · Mellow Next")
        left.pixel(PLUM)
        key("l", value=base + "/lake?west")
        left.title("West shore · Mellow Next")
        left.pixel(color)
        right.title("Lake journal · Mellow Next")
        right.focus()
        key("l", value=base + "/notes?step=3")
        right.title("Review notes · Mellow Next")
        right.pixel(PLUM)
        time.sleep(0.3)
        left.title("West shore · Mellow Next")
        before = visits.copy()
        print("Each window visited a different page while sync was paused.")

        left.focus()
        key("t", value="> resume sync")
        left.title("Review notes · Mellow Next")
        time.sleep(0.35)
        assert before == visits, visits
        key("t", value="> previous page")
        left.pixel(color)
        assert before == visits, visits
        checked("wtype", "-s", "80", "-M", "alt", "-k", "Left", "-m", "alt")
        left.pixel(PLUM)
        right.title("Review notes · Mellow Next")
        print(
            "The losing window kept its local back stack. Sync fetched neither address."
        )

        before = visits.copy()
        key("t", value="> offline addresses")
        checked("wtype", "-s", "160", "-k", "Return")
        left.title("West shore · Mellow Next")
        left.pixel(color)
        time.sleep(0.45)
        right.title("Review notes · Mellow Next")
        assert visits == before + Counter({"/lake?west": 1}), visits
        right.focus()
        key("2")
        right.title("West shore · Mellow Next")
        right.pixel(color)
        key("1")
        right.title("Review notes · Mellow Next")
        right.pixel(PLUM)
        assert visits == before + Counter({"/lake?west": 2}), visits
        print(
            "Restoring the final offline address made a fresh tab. The winning address is still open."
        )

        before = visits.copy()
        key("2")
        right.title("West shore · Mellow Next")

        def rename(window, name):
            window.focus()
            checked(
                "wtype", "-s", "150", "-k", "F2", "-s", "170",
                "-d", "20", name, "-s", "90", "-k", "Return",
            )
            window.title(name + " · Mellow Next")

        def review(action):
            key("t", value="> review conflicts")
            checked(
                "wtype", "-s", "180", "-k", "Return", "-s", "160",
                "-k", action, "-s", "160",
            )

        left.focus()
        key("t", value="> work offline")
        time.sleep(0.35)
        rename(left, "Moon tide")
        rename(right, "High tide")
        time.sleep(0.4)
        left.focus()
        key("t", value="> resume sync")
        left.title("High tide · Mellow Next")
        review("Escape")
        right.title("High tide · Mellow Next")
        review("Down")
        checked("wtype", "-k", "Return")
        left.title("Moon tide · Mellow Next")
        right.title("Moon tide · Mellow Next")
        assert visits == before, visits
        print(
            "Reviewing a conflicting name kept both pages live and applied the "
            "chosen name on both devices."
        )

        # Create a grid independently on each peer. The two grids use
        # different stable IDs and contain the same tabs in opposite order.
        key("t", value="> work offline")
        time.sleep(0.35)
        key("s", shift=True, value="Review notes")
        left.pixel(color, x=390)
        left.pixel(PLUM, x=795)
        right.focus()
        key("1")
        right.title("Review notes · Mellow Next")
        key("s", shift=True, value="Moon tide")
        right.pixel(PLUM, x=390)
        right.pixel(color, x=795)
        time.sleep(0.35)
        left.focus()
        key("t", value="> resume sync")
        left.pixel(PLUM, x=390)
        left.pixel(color, x=795)
        time.sleep(0.35)
        loaded = visits.copy()
        review("Down")
        checked("wtype", "-k", "Return")
        for peer in [left, right]:
            peer.pixel(color, x=390)
            peer.pixel(PLUM, x=795)
        assert visits == loaded, visits
        print("Both windows adopted the reviewed split without reloading either pane.")


def exercise_form_redirect(root, mixed, *, webkit=False):
    with (
        site(webkit=webkit) as (base, visits, requests),
        private_display(root, 2, WIDTH) as (start, db),
    ):
        clients = []
        for i in (1, 2):
            process = start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )
            wait("window layout", lambda expected=i: len(windows(APP_ID)) == expected)
            clients.append(process)
        left, right = map(Window, clients)
        time.sleep(0.35)
        left.focus()
        if mixed or webkit:
            default_engine(mixed, webkit=webkit)
        color = GECKO if mixed else BLUE
        key("t", value=base + "/booking")
        left.pixel(color)
        left.title("Booking · Mellow Next")
        time.sleep(0.45)
        right.focus()
        key("1")
        right.title("Booking · Mellow Next")
        right.pixel(color)
        left.focus()
        checked("wtype", "-s", "200", "-k", "Return")
        left.pixel(GREEN)
        time.sleep(0.6)
        assert requests["/receipt"] == 1 and not requests["/receipt?review"], requests
        right.title("Booking · Mellow Next")
        right.pixel(color)
        # Reload the rewritten address with a bodyless request. Any copy on
        # the peer would load the same URL or the next history entry.
        checked("wtype", "-k", "Return")
        left.pixel("407861")
        time.sleep(0.6)
        assert requests["/receipt?review"] == 1 and not requests["/receipt?confirm"], requests
        right.title("Booking · Mellow Next")
        right.pixel(color)
        checked("wtype", "-k", "Return")
        left.pixel("da884a")
        right.pixel("da884a")
        right.title("Trail guide · Mellow Next")
        assert requests["/receipt"] == requests["/receipt?review"] == 1, requests
        assert not requests["/receipt?confirm"], requests
        assert visits["POST"] == 1 and visits["/finished"] == 2, visits
        assert not requests["/send"] and visits["/booking"] == 2, requests
        # A separate visit to the same address should sync. The original
        # receipt must still stay local when restored from history.
        key("l", value=base + "/receipt?confirm")
        left.pixel("9c65a5")
        right.pixel("9c65a5")
        checked("wtype", "-s", "150", "-M", "alt", "-k", "Left", "-m", "alt")
        left.pixel("da884a")
        right.pixel("da884a")
        right.title("Trail guide · Mellow Next")
        checked("wtype", "-s", "150", "-M", "alt", "-k", "Left", "-m", "alt")
        left.pixel("9c65a5")
        checked("wtype", "-s", "250", "-k", "Return")
        left.pixel("7758bd")
        time.sleep(0.55)
        right.title("Trail guide · Mellow Next")
        right.pixel("da884a")
        assert requests["/receipt?confirm"] in (2, 3) and not requests["/receipt?corrected"], requests
        for color in ("da884a", "9c65a5"):
            checked("wtype", "-s", "180", "-M", "alt", "-k", "Right", "-m", "alt")
            left.pixel(color)
        right.pixel("9c65a5")
        assert visits["POST"] == 1 and not requests["/receipt?corrected"], requests
        print("Back kept the original receipt on this device. Forward shared the separate visit to the same address.")


def exercise_cached_draft(left, right, base, visits, requests, color):
    memo = "Harbour memo · Mellow Next"
    ridge = "Marble Ridge · Mellow Next"

    def private():
        shown = [w["name"] for w in windows(APP_ID)] + [str(path) for path in requests]
        assert not any(word in text for text in shown for word in DRAFT.split()), shown

    key("t", value=base + "/memo")
    left.title(memo)
    left.pixel(color)
    # A live copy on the other device shows each shared address by itself.
    # An unselected tab gives no sign of its arrival. Selecting it again is harmless.
    def selected():
        key("1")
        try:
            return wait_for(lambda: right.get()["name"] == memo, seconds=1)
        except TimeoutError:
            return False

    right.focus()
    wait("selection on the other device", selected)
    right.pixel(color)
    left.focus()
    checked("wtype", "-s", "150", "-d", "30", DRAFT)
    left.pixel(GREEN)
    private()
    checked("wtype", "-s", "100", "-k", "Tab", "-s", "70", "-k", "Return")
    for window in (left, right):
        window.title(ridge)
        window.pixel(PLUM)
    checked("wtype", "-s", "150", "-M", "alt", "-k", "Left", "-m", "alt")
    left.title(memo)
    left.pixel(RESTORED)
    right.title(memo)
    right.pixel(color)
    private()
    loads = visits.copy()
    # Nothing touches the form between Back and the close on the other device.
    right.focus()
    key("w")
    right.title(EMPTY)
    left.title(EMPTY)
    left.pixel(RESTORED)
    left.focus()
    key("t", value="> reopen address")
    left.title(memo)
    left.pixel(color)
    key("t", value="> recovered")
    left.pixel(RESTORED)
    assert visits == loads + Counter({"/memo": 1}), visits
    private()
    print(
        "Back restored the draft. After the other device closed the tab, the draft stayed in Recovered on this device."
    )


def exercise_history(root, mixed, cached=False):
    with (
        site() as (base, visits, requests),
        private_display(root, 2, WIDTH) as (start, db),
    ):
        clients = []
        for i in (1, 2):
            process = start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )
            wait("window layout", lambda expected=i: len(windows(APP_ID)) == expected)
            clients.append(process)
        left, right = map(Window, clients)
        time.sleep(0.35)
        left.focus()
        if mixed:
            default_engine(True)
        color = GECKO if mixed else BLUE
        if cached:
            exercise_cached_draft(left, right, base, visits, requests, color)
            return
        key("t", value=base + "/notes")
        left.pixel(color)
        left.title("Field notes · Mellow Next")
        checked("wtype", "-s", "150", "-d", "30", DRAFT)
        left.pixel(GREEN)
        left.title("Review notes · Mellow Next")
        time.sleep(0.45)
        right.title(EMPTY)
        assert not requests["/notes?step=2"] and not requests["/notes?step=3"], requests
        right.focus()
        key("1")
        right.title("Review notes · Mellow Next")
        right.pixel(PLUM)
        assert visits == {"/notes": 1, "/notes?step=3": 1}, visits
        left.pixel(GREEN)
        print(
            "The last in-page address reached the peer without loading intermediate steps."
        )
        key("w")
        right.title(EMPTY)
        left.title(EMPTY)
        left.pixel(GREEN)
        left.focus()
        checked("wtype", "-s", "100", "x")
        left.pixel("ffdddd")
        checked("wtype", "-s", "100", "-k", "BackSpace")
        left.pixel(GREEN)
        right.focus()
        key("t", shift=True)
        right.title("Review notes · Mellow Next")
        right.pixel(PLUM)
        time.sleep(0.25)
        left.pixel(GREEN)
        assert visits == {"/notes": 1, "/notes?step=3": 2}, visits
        print(
            "The draft stayed editable after a remote close. Undo on the peer opened only the final address."
        )

        # A site shortcut and Space to scroll are trusted keystrokes, but
        # neither edits a field. Closing this page needs no discard prompt.
        checked("wtype", "-s", "100", "s", "-k", "space")
        right.pixel(GREEN)
        time.sleep(0.35)
        key("w")
        right.title(EMPTY)
        left.pixel(GREEN)
        print("A page shortcut and Space did not create an unsaved form.")
        left.focus()
        key("t", shift=True)
        left.title("Review notes · Mellow Next")
        left.pixel(PLUM)
        time.sleep(0.25)
        assert visits == {"/notes": 1, "/notes?step=3": 3}, visits
        right.title(EMPTY)
        key("t", value="> recovered")
        left.pixel(GREEN)
        print("Undo on the other device restored the last address and kept the draft.")


def exercise_switcher(root, mixed):
    with (
        site() as (base, visits, _),
        private_display(root, 2, WIDTH) as (start, db),
    ):

        def launch(i):
            return start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )

        first = launch(1)
        wait("first browser", lambda: len(windows(APP_ID)) == 1)
        second = launch(2)
        wait("second browser", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)
        time.sleep(0.35)
        left.focus()
        if mixed:
            default_engine(True)
        color = GECKO if mixed else BLUE
        key("t", value=base + "/lake")
        left.pixel(color)
        checked("wtype", "-s", "150", "-d", "20", DRAFT)
        left.pixel(GREEN)
        right.focus()
        key("t", value=base + "/ridge")
        right.title("Marble Ridge · Mellow Next")
        right.pixel(PLUM)
        key("t", value=base + "/files")
        right.title("Trail map · Mellow Next")
        right.pixel(color)
        left.focus()
        key("t", value=base + "/lake?west")
        west = "West shore · Mellow Next"
        lake = "Lake journal · Mellow Next"
        left.title(west)
        left.pixel(color)
        original = {"/lake": 1, "/lake?west": 1, "/ridge": 1, "/files": 1}
        assert visits == original, visits

        # The most recent tab is deliberately not the preceding row.
        key("Tab")
        left.title(lake)
        left.pixel(GREEN)
        key("Tab")
        left.title(west)
        left.pixel(color)
        print("Quick Ctrl+Tab returns to the last local tab with its draft intact.")

        # Hold on the unloaded Ridge address, cancel, then pass over it
        # and release on the map. Only that final choice may fetch a page.
        chord = [
            "wtype",
            "-s",
            "80",
            "-M",
            "ctrl",
            "-k",
            "Tab",
            "-k",
            "Tab",
            "-s",
            "530",
        ]
        checked(*chord, "-k", "Escape", "-m", "ctrl", "-s", "160")
        left.title(west)
        left.pixel(color)
        assert visits == original, visits

        def corner():
            origin = left.get()["rect"]["x"]
            return checked("grim", "-g", f"{origin + 570},138 1x1", "-t", "ppm", "-")[
                -3:
            ]

        before = corner()
        chord[-1] = "1450"
        held = start("held", *chord, "-m", "ctrl", "-s", "120")
        wait("switcher painted", lambda: corner() != before)
        left.title(west)
        right.focus()
        assert held.wait(timeout=4) == 0
        left.focus()
        left.title(west)
        left.pixel(color)
        assert visits == original, visits
        print("Leaving the window cancels a held switch. Page focus stays local.")

        chord[-1] = "410"
        checked(*chord, "-k", "Tab", "-s", "245", "-m", "ctrl")
        left.title("Trail map · Mellow Next")
        left.pixel(color)
        original["/files"] += 1
        assert visits == original, visits
        print("Cancelling or passing a remote tab in the switcher did not load it.")

        # Page Up and Page Down use sidebar order even with a different
        # recent order. Ctrl+Shift+Tab traverses recency in reverse.
        key("Page_Down")
        left.title(west)
        key("Page_Up")
        left.title("Trail map · Mellow Next")
        key("Tab", shift=True)
        left.title("Marble Ridge · Mellow Next")
        left.pixel(PLUM)
        original["/ridge"] += 1
        assert visits == original, visits
        key("1")
        left.title(lake)
        left.pixel(GREEN)
        right.title("Trail map · Mellow Next")
        print(
            "Forward, reverse and sidebar order use local focus. The other device stayed on the map."
        )


def exercise_finder_reorder(root, mixed):
    with (
        site() as (base, visits, requests),
        private_display(root, 2, WIDTH) as (start, db),
    ):

        def launch(i):
            return start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )

        first = launch(1)
        wait("first browser", lambda: len(windows(APP_ID)) == 1)
        second = launch(2)
        wait("peer", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)
        time.sleep(0.35)
        left.focus()
        if mixed:
            default_engine(True)
        app = " · Mellow Next"
        # The query is a loopback address. Its first result opens that
        # address, so no Enter in this check can reach a search service.
        query = base.removeprefix("http://") + "/l"
        ridge = "Marble Ridge"

        def rename(title):
            # A name such as "Alder: west" is neither an address nor a search,
            # should these keys ever land in Finder instead of the name field.
            checked(
                "wtype", "-s", "150", "-k", "F2", "-s", "170",
                "-d", "20", title, "-s", "90", "-k", "Return",
            )
            right.title(title + app)

        def reached_left(title):
            # The left window shows Ridge, which matches no query below. Its
            # title follows that sidebar row under an open Finder as well.
            # One device's edits arrive in order, so once this name shows on
            # the left, the earlier peer edits are in the left's results.
            nonlocal ridge
            right.focus()
            key("1")
            right.title(ridge + app)
            right.pixel(PLUM)
            rename(title)
            left.title(title + app)
            ridge = title

        def highlight(row):
            left.focus()
            key("t")
            steps = ["-k", "Down", "-s", "75"] * row
            checked("wtype", "-s", "90", "-d", "6", query, "-s", "80", *steps)

        def close_on_peer(digit, title):
            right.focus()
            key(digit)
            right.title(title + app)
            key("w")
            wait("the peer closed its tab", lambda: right.get()["name"] != title + app)

        def enter_opens_nothing(path, title, shade):
            # Finder stays open on a result that is gone. A fresh tab then
            # proves it: Ctrl+Tab returns to the tab selected before that
            # one, which is Ridge only when Enter selected nothing else.
            left.focus()
            checked(
                "wtype", "-s", "80", "-k", "Return", "-s", "120", "-k", "Escape", "-s", "80"
            )
            key("t", value=base + path)
            left.title(title + app)
            left.pixel(shade)
            loaded[path] = 1
            key("Tab")
            left.title(ridge + app)
            left.pixel(PLUM)
            assert visits == loaded, visits
            assert not requests["/l"], requests

        # The peer makes every tab, in a known sidebar order. The left never
        # loads a tab that closes later, so its history adds no results.
        right.focus()
        key("t", value=base + "/ridge")
        right.title(ridge + app)
        right.pixel(PLUM)
        key("t", value=base + "/lake")
        right.title("Lake journal" + app)
        key("t", value=base + "/links")
        right.title("Walks near the lake" + app)
        key("t", value=base + "/lake?west")
        right.title("West shore" + app)
        left.focus()
        # The row may still be on its way. Selecting it twice does no harm.
        wait("Ridge on the left", lambda: key("1") or left.get()["name"] == ridge + app)
        left.pixel(PLUM)
        reached_left("Ridge: one")
        loaded = {"/ridge": 2, "/lake": 1, "/links": 1, "/lake?west": 1}
        assert visits == loaded, visits

        # Results sort by name: Lake journal, Walks near the lake, West shore.
        # The new name moves West shore from the last row to the first.
        highlight(3)
        right.focus()
        key("4")
        right.title("West shore" + app)
        rename("Alder: west")
        reached_left("Ridge: two")
        left.focus()
        checked("wtype", "-s", "80", "-k", "Return")
        left.title("Alder: west" + app)
        wait("the renamed tab's own address", lambda: visits["/lake?west"] == 2)
        loaded["/lake?west"] = 2
        assert visits == loaded, visits
        assert not requests["/l"], requests
        print(
            "Enter opened the highlighted tab after a rename on the other device reordered the results."
        )

        # Alder: west, Lake journal, Walks near the lake. Without Lake
        # journal, the row that was highlighted holds Walks near the lake.
        key("1")
        left.title(ridge + app)
        left.pixel(PLUM)
        highlight(2)
        close_on_peer("2", "Lake journal")
        reached_left("Ridge: three")
        enter_opens_nothing("/finished", "Trail guide", "da884a")
        print("Enter did not open another tab after the other device closed the highlighted tab.")

        # Alder: west, Walks near the lake. Without the last result, a row
        # number past the end would fall back to opening the typed address.
        highlight(2)
        close_on_peer("2", "Walks near the lake")
        reached_left("Ridge: four")
        enter_opens_nothing("/detour", "Later address", GREEN)
        print("Enter did not submit the typed address after the last result closed.")


def exercise_search_history(root, mixed):
    from reader_test import ScreenReader

    with (
        site() as (base, visits, _),
        private_display(root, 2, WIDTH) as (start, db),
    ):
        # The isolated AT-SPI bus reports the rows and the status line, so no
        # step has to guess when a history read has landed.
        reader = ScreenReader(start, root)
        role = reader.roles
        clients = []
        for i in (1, 2):
            process = start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )
            wait("window layout", lambda expected=i: len(windows(APP_ID)) == expected)
            clients.append(process)
        left, right = map(Window, clients)
        time.sleep(0.35)
        left.focus()
        if mixed:
            default_engine(True)
        app = " · Mellow Next"
        page, title = "/notes?step=3", "Review notes"
        host = base.removeprefix("http://")
        # Text typed into Finder by mistake must stay on the loopback site.
        # A title is only typed after the reader has seen the history field.
        by_address = host + "/notes?step"
        # The typed address is the wizard's first page, which nothing here
        # visits before the end. The visited page only shares its prefix.
        in_finder = host + "/notes"
        loads = 0

        def typed(text):
            checked("wtype", "-s", "90", "-d", "6", text, "-s", "60")

        def press(*names):
            for name in names:
                checked("wtype", "-s", "80", "-k", name)

        def history_sheet():
            key("h", shift=True)
            reader.control("Search history", role.ENTRY, reader.focused)

        def finder():
            key("t")
            reader.control("Search or enter an address", role.ENTRY, reader.focused)

        def status(text):
            reader.wait(lambda nodes: any(name == text for name, _, _ in nodes))

        def visit_rows(nodes):
            # A history row is named after its title, site and time.
            return sum(
                kind == role.BUTTON and name.startswith(title + ", ")
                for name, kind, _ in nodes
            )

        def suggestions(nodes):
            return sum(kind == role.BUTTON and name == title for name, kind, _ in nodes)

        def highlight(name):
            def reached(nodes):
                return any(
                    n == name and kind == role.BUTTON and bits & (1 << reader.focused)
                    for n, kind, bits in nodes
                )

            for _ in range(12):
                try:
                    reader.wait(reached, seconds=1.5)
                    return
                except TimeoutError:
                    press("Down")
            reader.wait(reached)

        def opened():
            nonlocal loads
            loads += 1
            left.title(title + app)
            left.pixel(PLUM)
            assert visits == {page: loads}, visits
            # The visit is recorded once the load has succeeded.
            time.sleep(0.4)

        def close():
            key("w")
            left.title(EMPTY)

        history_sheet()
        status("No visits yet.")
        press("Escape")

        key("t", value=base + page)
        opened()
        close()

        history_sheet()
        typed(by_address)
        reader.wait(lambda nodes: visit_rows(nodes) == 1)
        press("Return")
        opened()
        close()
        print("Search history found a closed tab by its address and opened it again.")

        # Opening the result was a visit of its own. Words from the title
        # match in any letter case and in any order.
        history_sheet()
        typed("NOTES review")
        reader.wait(lambda nodes: visit_rows(nodes) == 2)
        press("Down", "Return")
        opened()
        close()
        print("Each visit to the same page has its own row in Search history.")

        finder()
        typed(in_finder)
        reader.wait(lambda nodes: suggestions(nodes) == 1)
        press("Down")
        reader.control(title, role.BUTTON, reader.focused)
        press("Return")
        opened()
        close()
        print("Finder suggested the page once after three visits and opened it.")

        # Leave the second device's results open while clearing the first.
        # The second window has never loaded this address.
        right.focus()
        history_sheet()
        typed("review notes")
        reader.wait(lambda nodes: visit_rows(nodes) == 4)
        right.title(EMPTY)
        assert visits == {page: loads}, visits
        left.focus()
        key("h")
        highlight("Clear history…")
        press("Return")
        highlight("Clear history")
        press("Return")

        status("No matching visits.")
        reader.wait(lambda nodes: visit_rows(nodes) == 0)
        right.focus()
        press("Escape")
        left.focus()
        print("All four visits appeared in the other window, then disappeared after Clear history.")

        history_sheet()
        status("No visits yet.")
        typed(by_address)
        status("No matching visits.")
        # Enter has no row to open and never falls back to the typed text.
        press("Return")
        time.sleep(0.3)
        press("Escape")
        left.title(EMPTY)
        assert visits == {page: loads}, visits

        finder()
        typed(in_finder)
        # Twice the time Finder takes to follow a change in the history.
        time.sleep(1.2)
        assert not suggestions(reader.wait(bool))
        # Only the typed address is left, so Down stays on it.
        press("Down", "Return")
        left.title("Field notes" + app)
        left.pixel(GECKO if mixed else BLUE)
        assert visits == {page: loads, "/notes": 1}, visits
        print("After Clear history, neither Search history nor Finder offered the page.")


def exercise_ladybird_preview(root, mixed):
    from reader_test import ScreenReader

    # The app passes only the driver variable on to the helper it starts.
    helper = Path(os.environ["MELLOW_LADYBIRD_BROWSER"]).resolve(strict=True)

    with (
        site() as (base, visits, _),
        private_display(root, 2, WIDTH) as (start, db),
    ):
        reader = ScreenReader(start, root)
        clients = []
        for i in (1, 2):
            process = start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )
            wait("window layout", lambda expected=i: len(windows(APP_ID)) == expected)
            clients.append(process)
        left, _ = map(Window, clients)
        time.sleep(0.35)
        left.focus()

        def press(*args):
            checked("wtype", "-s", "120", *args, "-s", "80")

        def saved():
            (path,) = (root / "db-1").glob("*.sqlite")
            with closing(
                sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=3)
            ) as data:
                history = {row for (row,) in data.execute("SELECT id FROM visits")}
            return journal_ops(path, own=True), history

        def shown(*phrases):
            # The rail's text is not in the accessibility tree.
            origin = left.get()["rect"]["x"]
            capture = checked("grim", "-s", "2", "-g", f"{origin},0 {WIDTH}x760", "-")
            text = sp.run(
                ["tesseract", "stdin", "stdout", "--psm", "11"],
                input=capture, capture_output=True, timeout=6, check=True,
            ).stdout.decode()
            letters = re.sub("[^a-z]", "", text.lower())
            return all(phrase in letters for phrase in phrases)

        original = "Alder lantern · Mellow Next"
        key("t", value=base + "/lantern")
        left.title(original)
        left.pixel(BLUE)
        press("g")
        left.pixel(GREEN)
        assert visits == {"/lantern": 1}, visits
        # The visit is recorded once the load has succeeded.
        time.sleep(1.2)
        before = saved()
        assert before[0] and before[1], "The original tab was not saved."
        assert not renderer_children(clients[0], helper)

        key("e")
        item = "Try in Ladybird"

        def highlighted(nodes):
            return any(
                name == item
                and role == reader.roles.BUTTON
                and states & (1 << reader.focused)
                for name, role, states in nodes
            )

        reader.control(item, reader.roles.BUTTON)
        for _ in range(12):
            try:
                reader.wait(highlighted, seconds=1.5)
                break
            except TimeoutError:
                press("-k", "Down")
        reader.wait(highlighted)
        press("-k", "Return")

        left.title("Ladybird Preview · Mellow Next")
        # A new document, so it lacks the color chosen in the original tab.
        left.pixel(BLUE)
        wait(
            "Ladybird helper",
            lambda: len(renderer_children(clients[0], helper)) == 1,
        )
        wait_for(lambda: shown("ladybirdpreview", "alderlantern"), seconds=30)
        assert visits == {"/lantern": 2}, visits
        press("m")
        left.pixel(RESTORED)
        print("Try in Ladybird loaded the page, showed its title and took a key press.")

        # Wait beyond the short in-flight input guard. The adapter's edit
        # report must still protect possible drafts when leaving the preview.
        time.sleep(0.5)
        press("-k", "Escape")
        reader.control("Close anyway", reader.roles.BUTTON, reader.focused)
        press("-k", "Return")
        left.title(original)
        left.pixel(GREEN)
        wait("helper exit", lambda: not renderer_children(clients[0], helper))
        time.sleep(1.2)
        assert visits == {"/lantern": 2}, visits
        assert saved() == before, "Ladybird Preview changed saved tabs or history."
        print("Escape returned to the original tab. The preview saved no tab or visit.")


def exercise_cleanup(root, mixed):
    with (
        site() as (base, visits, _),
        private_display(root, 2, WIDTH) as (start, db),
    ):

        def launch(i, name):
            return start(
                name,
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )

        def leases():
            return set(root.glob("mellow-next-*/*.lease"))

        first = launch(1, "peer-1")
        wait("first browser", lambda: len(windows(APP_ID)) == 1)
        second = launch(2, "peer-2")
        wait("second browser", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)
        time.sleep(0.35)
        left.focus()
        if mixed:
            default_engine(True)
        color = GECKO if mixed else BLUE
        key("t", value=base + "/stay")
        left.pixel(color)
        (old,) = leases()
        stale = old.with_suffix("")
        assert stale.is_dir()
        right.focus()
        key("1")
        right.pixel(color)
        (live,) = leases() - {old}
        owner = live.with_suffix("")
        assert owner.is_dir()
        # A forced shell exit skips every Rust destructor. Keep the second
        # browser open in the same temp directory throughout recovery.
        binary = helper_binary(mixed)
        (helper,) = renderer_children(first, binary)
        with suspended(first, binary, helper) as fd:
            # Even a helper that cannot handle EOF must get no more time
            # to write after the browser is gone.
            exited = select.poll()
            exited.register(fd, select.POLLIN)
            first.kill()
            first.wait(timeout=8)
            if not exited.poll(3000):
                raise RuntimeError("The suspended page helper outlived its browser")
        wait("only the peer is active", lambda: len(windows(APP_ID)) == 1)
        assert leases() == {old, live}
        start("keyboard-restored", "wtype", "-k", "Escape", "-s", "3600000")
        time.sleep(0.25)
        before = visits.copy()
        back = launch(1, "peer-restored")
        left = Window(back)
        wait("closed helper cleanup", lambda: not old.exists() and not stale.exists())
        assert leases() == {live} and owner.is_dir()
        assert visits == before
        right.focus()
        key("t", value=base + "/article")
        right.pixel(GREEN)
        print(
            "Relaunch cleared only the crashed browser's profile. The peer stayed signed in."
        )
        left.focus()
        key("2")
        left.pixel(PLUM)
        # Leave one profile parked in the first browser and a dedicated
        # Preview helper open in the second. Both need an orderly teardown.
        key("t", value="> new isolated")
        checked(
            "wtype", "-s", "150", "-d", "10", "Workshop", "-s", "70", "-k", "Return"
        )
        left.title("Workshop · Isolated Space · Mellow Next")
        key("t", value=base + "/stay")
        left.pixel(color)
        checked(
            BIN / "mellow-desktop",
            "--data",
            root / "db-2",
            "--profile",
            db / "peer-2.mellow.json",
            "--preview",
            base + "/entry",
        )
        right.title("Preview · Mellow Next")
        right.pixel(color)
        assert len(leases()) == 4
        for process, window in [(back, left), (second, right)]:
            window.focus()
            key("q")
            status = process.wait(timeout=12)
            if status != 0:
                raise RuntimeError(f"Browser exit status {status}")
        assert not leases()
        assert not owner.exists() and not stale.exists()
        start("keyboard-final", "wtype", "-k", "Escape", "-s", "3600000")
        time.sleep(0.25)
        solo = start(
            "peer-solo",
            BIN / "mellow-desktop",
            "--data",
            root / "db-2",
            "--profile",
            db / "peer-2.mellow.json",
            "--preview",
            base + "/entry",
        )
        wait("only Preview", lambda: len(windows(APP_ID)) == 1)
        window = Window(solo, WIDTH * 2)
        window.title("Preview · Mellow Next")
        window.pixel(color)
        assert len(leases()) == 1
        window.focus()
        (preview,) = renderer_children(solo, binary)
        with suspended(solo, binary, preview):
            key("q")
            assert solo.wait(timeout=12) == 0
            assert not leases(), "The standalone Preview left a temporary profile"
        print("Clean exits removed all temporary homes without another launch.")


def start_chooser(root, start):
    import sys
    from xml.sax.saxutils import escape

    # Hyprland already needs a bus before launching this fixture.
    # Keep the mock portal off the compositor's bus in both setups.
    chooser = root / "mellow-browser-chooser"
    chooser.mkdir(mode=0o700)
    address = f"unix:path={chooser}/bus"
    session = dict(os.environ, DBUS_SESSION_BUS_ADDRESS=address)
    folder = chooser / "Samples"
    folder.mkdir()
    (chooser / "stand-in").touch()
    config = root / "chooser.conf"
    config.write_text(f"""<busconfig>
      <type>session</type><auth>EXTERNAL</auth>
      <listen>{escape(address)}</listen>
      <policy context="default"><allow send_destination="*"/><allow receive_sender="*"/><allow own="*"/></policy>
    </busconfig>""")
    start(
        "dbus",
        "dbus-daemon",
        "--nofork",
        "--nopidfile",
        "--config-file=" + str(config),
    )
    wait("private bus", lambda: (chooser / "bus").is_socket())
    portal = start(
        "portal", sys.executable, ROOT / "scripts/tests/file_chooser.py",
        env=dict(session, XDG_RUNTIME_DIR=str(chooser)),
    )
    wait(
        "portal startup",
        lambda: (chooser / "portal-ready").exists() or portal.poll() is not None,
    )
    assert portal.poll() is None, (root / "portal").read_text()
    return chooser, session


def exercise_uploads(root, mixed, *, webkit=False):
    with (
        site(webkit=webkit) as (base, visits, requests),
        private_display(root, 2, WIDTH) as (start, db),
    ):
        chooser, session = start_chooser(root, start)
        folder = chooser / "Samples"
        (folder / "Trail notes.txt").write_text("Willow pass")
        (folder / "Ridge.csv").write_text("distance,altitude")

        def launch(i):
            return start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
                env=session,
            )

        first = launch(1)
        wait("first browser", lambda: len(windows(APP_ID)) == 1)
        second = launch(2)
        wait("peer", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)
        time.sleep(0.35)
        left.focus()
        if mixed or webkit:
            default_engine(mixed, webkit=webkit)
        background = GECKO if mixed else BLUE
        key("t", value=base + "/submit")
        left.title("Upload samples · Mellow Next")
        left.pixel(background, x=850)
        right.title(EMPTY)

        def activate():
            checked("wtype", "-s", "140", "-k", "Tab", "-s", "70", "-k", "Return")

        def wait_for_picker():
            def pending():
                x = left.get()["rect"]["x"] + 850
                color = checked("grim", "-g", f"{x},145 1x1", "-t", "ppm", "-")[-3:]
                return all(
                    abs(actual - (base * 173 + tint * 82) / 255) <= 2
                    for actual, base, tint in zip(
                        color, bytes.fromhex(background), (13, 16, 35), strict=True
                    )
                )

            wait("upload card", pending)
            time.sleep(0.31)

        def ask(multiple=False):
            checked(
                "wtype",
                "-s",
                "250",
                "-k",
                "m" if multiple else "s",
                "-s",
                "140",
                "-k",
                "Return",
            )
            wait_for_picker()

        def pick(seq, multiple=False):
            activate()
            try:
                wait("file chooser", lambda: (chooser / f"asked-{seq}").is_file())
            except TimeoutError:
                print((root / "portal").read_text()[-800:])
                raise
            assert (chooser / f"asked-{seq}").read_text() == (
                "many" if multiple else "one"
            )

        def reply(seq, cancel=False):
            if cancel:
                (chooser / f"cancel-{seq}").touch()
            (chooser / f"send-{seq}").touch()
            wait("file picker response", lambda: (chooser / f"answered-{seq}").is_file())
            time.sleep(0.44)

        ask()
        checked("wtype", "-k", "Return")
        left.pixel(background, x=850)
        assert not (chooser / "asked-1").exists()
        ask()
        pick(1)
        reply(1, cancel=True)
        left.pixel(background, x=850)
        ask()
        pick(2)
        reply(2)
        wait_for_picker()
        checked("wtype", "-k", "Escape")
        left.pixel(background, x=850)
        assert requests["/shared"] == 0 and visits["/submit"] == 1
        print(
            "Cancelling at the request, in the file chooser or during review shares nothing."
        )
        ask()
        pick(3)
        reply(3)
        wait_for_picker()
        activate()
        left.title("Shared one · Mellow Next")
        left.pixel(background, x=850)
        assert requests["/shared"] == 1
        ask(True)
        pick(4, True)
        reply(4)
        wait_for_picker()
        activate()
        left.title("Shared two · Mellow Next")
        left.pixel(background, x=850)
        assert requests["/shared"] == 2
        assert visits["/submit"] == 1
        right.title(EMPTY)
        print("The page receives only reviewed files. The peer never loads the form.")
        key("t", value=base + "/submit")
        left.title("Upload samples · Mellow Next")
        left.pixel(background, x=850)
        ask()
        pick(5)
        right.focus()
        key("2")
        right.title("Upload samples · Mellow Next")
        wait("peer opened the form", lambda: visits["/submit"] >= 3)
        right.pixel(background, x=850)
        key("w")
        wait(
            "the other device closes the requesting page",
            lambda: left.get()["name"] != "Upload samples · Mellow Next",
        )
        reply(5)
        left.focus()
        key("t", value=base + "/ridge")
        left.title("Marble Ridge · Mellow Next")
        assert requests["/shared"] == 2 and visits["/submit"] == 3, (requests, visits)
        print("After a remote close, a late picker result cannot reach a new tab.")


SAVING = "Saving…"
# The browser waits five seconds for a busy journal (rusqlite's default).
# Give up sooner so the waiting edit can still be saved.
SAVING_LIMIT = 3
# Everything after Enter must finish before that wait can end by itself.
HELD_LIMIT = 4.5


def journal_ops(path, own=False):
    # Envelopes are sealed. Count edits by their operation IDs.
    query = "SELECT op FROM journal"
    if own:
        query += " WHERE local_counter IS NOT NULL"
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=3)) as db:
        return {op for (op,) in db.execute(query)}


@contextmanager
def busy_journal(path):
    # A second writer holds SQLite's write lock, as a slow disk would. Only
    # this device's saves wait. Leaving the block lets a waiting save finish.
    with closing(sqlite3.connect(path, isolation_level=None, timeout=3)) as writer:
        writer.execute("BEGIN IMMEDIATE")
        try:
            yield
        finally:
            writer.execute("ROLLBACK")


def reject_field_save(reader, sender, entry, saving):
    with closing(sqlite3.connect(sender, isolation_level=None)) as db:
        db.execute(
            "CREATE TRIGGER smoke_reject_field BEFORE INSERT ON journal "
            "WHEN NEW.local_counter IS NOT NULL "
            "BEGIN SELECT RAISE(FAIL, 'test write failure'); END"
        )
        try:
            checked("wtype", "-k", "Return")
            reader.control("Could not save this edit.", reader.roles.STATUS_BAR)
            reader.control(entry, reader.roles.ENTRY, reader.focused)
            return reader.wait(lambda nodes: not saving(nodes))
        finally:
            db.execute("DROP TRIGGER smoke_reject_field")


def exercise_pending_rename(reader, left, right, root, old):
    # Both windows show the tab `old`. Its name changes only when the rename
    # is in the journal. Until then, the rename sheet says it is saving.
    app = " · Mellow Next"
    draft, suffix = "Delayed", " wren"
    new = draft + suffix
    entry = "Rename tab or folder"
    (sender,) = (root / "db-1").glob("*.sqlite")
    (peer,) = (root / "db-2").glob("*.sqlite")

    def saving(nodes):
        return any(
            name == SAVING and bits & (1 << reader.showing) for name, _, bits in nodes
        )

    left.title(old + app)
    right.title(old + app)
    left.focus()
    checked("wtype", "-s", "150", "-k", "F2")
    reader.control(entry, reader.roles.ENTRY, reader.focused)
    checked("wtype", "-d", "20", draft, "-s", "90")
    before = journal_ops(sender, own=True)
    wait("earlier edits in the peer's journal", lambda: before <= journal_ops(peer))
    peer_before = journal_ops(peer)

    reject_field_save(reader, sender, entry, saving)
    titles = [window.get()["name"] for window in (left, right)]
    assert titles == [old + app] * 2, titles
    assert journal_ops(sender, own=True) == before
    assert journal_ops(peer) == peer_before

    # Appending only the suffix proves the rejected text stayed editable.
    checked("wtype", "-k", "End", "-s", "80", "-d", "20", suffix, "-s", "90")
    with busy_journal(sender):
        checked("wtype", "-k", "Return")
        try:
            nodes = reader.wait(saving, seconds=SAVING_LIMIT)
        except TimeoutError as error:
            raise AssertionError(
                f"The rename sheet did not show {SAVING} while the journal was locked."
            ) from error
        titles = [window.get()["name"] for window in (left, right)]
        assert titles == [old + app] * 2, titles
        assert all(name != new for name, _, _ in nodes), "A name changed before its save."
        checked("wtype", "-k", "Return", "-s", "80", "-k", "Return", "-s", "80")
        assert journal_ops(sender, own=True) == before
        assert journal_ops(peer) == peer_before
    left.title(new + app)
    right.title(new + app)
    reader.control(new, reader.roles.PAGE_TAB, reader.selected)
    reader.wait(lambda nodes: not saving(nodes))
    renamed = journal_ops(sender, own=True) - before
    assert len(renamed) == 1, renamed
    wait("the rename in the peer's journal", lambda: renamed <= journal_ops(peer))

    # Restore the name for the checks that follow. A queued extra Enter
    # would add a third operation.
    checked(
        "wtype", "-s", "150", "-k", "F2", "-s", "170",
        "-d", "20", old, "-s", "90", "-k", "Return",
    )
    left.title(old + app)
    right.title(old + app)
    reader.wait(lambda nodes: not saving(nodes))
    assert len(journal_ops(sender, own=True) - before) == 2
    print(
        f"The rename draft stayed editable after the save failed. Retrying showed {SAVING}, "
        "then changed both windows with one journal operation."
    )


def exercise_open_rename(reader, left, right, root, old):
    # The peer renames the tab while this window's rename editor is open.
    # Enter on that editor must not replace a name it never showed.
    app = " · Mellow Next"
    draft, suffix = old[:4], old[4:]
    theirs = "Tern notes"
    entry = "Rename tab or folder"
    (sender,) = (root / "db-1").glob("*.sqlite")
    (peer,) = (root / "db-2").glob("*.sqlite")

    def saving(nodes):
        return any(
            name == SAVING and bits & (1 << reader.showing) for name, _, bits in nodes
        )

    def editors(count):
        return lambda nodes: not saving(nodes) and count == sum(
            name == entry and kind == reader.roles.ENTRY for name, kind, _ in nodes
        )

    def settled():
        ours, others = journal_ops(sender), journal_ops(peer)
        return ours == others and ours

    left.focus()
    checked("wtype", "-s", "150", "-k", "F2")
    reader.control(entry, reader.roles.ENTRY, reader.focused)
    checked("wtype", "-d", "20", draft, "-s", "90")
    wait("earlier edits in both journals", settled)
    before = journal_ops(sender, own=True)
    peer_before = journal_ops(peer, own=True)

    right.focus()
    checked("wtype", "-s", "150", "-k", "F2")
    reader.wait(editors(2))
    checked("wtype", "-d", "20", theirs, "-s", "90", "-k", "Return")
    right.title(theirs + app)
    left.title(theirs + app)
    reader.wait(editors(1))
    assert len(journal_ops(peer, own=True) - peer_before) == 1
    assert journal_ops(sender, own=True) == before
    held = wait_for(settled)

    left.focus()
    reader.control(entry, reader.roles.ENTRY, reader.focused)
    checked("wtype", "-k", "Return")
    reader.control("Current name · " + theirs, reader.roles.STATUS_BAR, reader.showing)
    reader.wait(editors(1), seconds=3)
    reader.control(entry, reader.roles.ENTRY, reader.focused)
    titles = [window.get()["name"] for window in (left, right)]
    assert titles == [theirs + app] * 2, titles
    assert journal_ops(sender) == journal_ops(peer) == held, "A stale rename was saved."

    # Appending only the suffix proves the draft stayed. This Enter is a retry.
    checked("wtype", "-k", "End", "-s", "80", "-d", "20", suffix, "-s", "90", "-k", "Return")
    left.title(old + app)
    right.title(old + app)
    reader.wait(editors(0))
    wait("the retry in both journals", settled)
    assert len(journal_ops(sender, own=True) - before) == 1
    assert len(journal_ops(peer, own=True) - peer_before) == 1
    print(
        "A rename editor kept its draft when the peer renamed the tab. Its first "
        "Enter saved nothing, and a second Enter restored the original name."
    )


def exercise_page_event(reader, left, requests, turn, saving, deadline):
    # The page behind a waiting editor changes its title. Recording that title
    # needs the same journal, and must not stop the window until it is free.
    def within(label, check):
        try:
            return wait_for(check, seconds=max(0, deadline - time.monotonic()))
        except TimeoutError as error:
            raise AssertionError(f"{label} while the journal was locked.") from error

    def page_color():
        # Beside the editor. Its shade tints the page, so compare, don't match.
        x = left.get()["rect"]["x"] + WIDTH - 40
        return checked("grim", "-g", f"{x},400 1x1", "-t", "ppm", "-")[-3:]

    def full_screen(expected):
        checked("wtype", "-k", "F11")
        within(
            f"F11 did not turn full screen {'on' if expected else 'off'}",
            lambda: bool(left.get()["fullscreen_mode"]) == expected,
        )

    before = page_color()
    turn.set()
    within("The page did not change its title", lambda: requests["/tide-turned"])
    within("The window stopped painting its page", lambda: page_color() != before)
    # A window command must leave the pending editor attached to its save.
    full_screen(True)
    full_screen(False)
    reader.wait(saving, seconds=max(0, deadline - time.monotonic()))
    assert time.monotonic() < deadline, "The checks ran past the held-save deadline."


def exercise_pending_new_tab(reader, left, base, root, requests, turn):
    (sender,) = (root / "db-1").glob("*.sqlite")
    draft, suffix = "/rid", "ge"
    path, title = draft + suffix, "Marble Ridge"
    entry = "Search or enter an address"
    role = reader.roles

    def tabs(nodes):
        return Counter(name for name, kind, _ in nodes if kind == role.PAGE_TAB)

    def saving(nodes):
        return any(
            name == SAVING and bits & (1 << reader.showing) for name, _, bits in nodes
        )

    # Both trees include Space tabs. Let Coast reach the peer, which stays in
    # Personal, so this window contributes the only page tabs under test.
    key("t", value=base + "/tide")
    reader.control("High tide", role.PAGE_TAB, reader.selected)
    left.pixel(BLUE, x=WIDTH - 40, y=400)
    wait("the page waiting for its turn", lambda: requests["/wait-for-review"])
    before = tabs(reader.wait(lambda nodes: tabs(nodes)["Coast"] == 2))
    key("t")
    reader.control(entry, role.ENTRY, reader.focused)
    checked("wtype", "-d", "6", base + draft, "-s", "80")
    saved = journal_ops(sender, own=True)
    nodes = reject_field_save(reader, sender, entry, saving)
    assert tabs(nodes) == before, (tabs(nodes), before)
    assert journal_ops(sender, own=True) == saved
    assert requests[draft] == 0, requests

    # Finish the rejected address in the same editor before retrying.
    checked("wtype", "-k", "End", "-s", "80", "-d", "20", suffix, "-s", "90")
    with busy_journal(sender):
        deadline = time.monotonic() + HELD_LIMIT
        checked("wtype", "-k", "Return", "-s", "80", "-k", "Return", "-s", "80")
        try:
            nodes = reader.wait(saving, seconds=SAVING_LIMIT)
        except TimeoutError as error:
            raise AssertionError(
                f"The New tab editor did not show {SAVING} while the journal was locked."
            ) from error
        assert tabs(nodes) == before, (tabs(nodes), before)
        assert requests[draft] == requests[path] == 0, requests
        exercise_page_event(reader, left, requests, turn, saving, deadline)
        assert journal_ops(sender, own=True) == saved

    left.title(title + " · Mellow Next")
    reader.control(title, role.PAGE_TAB, reader.selected)
    # The sidebar only shows saved titles, so the page's title was not lost.
    others = before - Counter({"High tide": 1})
    turned = others + Counter({"Low tide": 1})
    reader.wait(
        lambda nodes: not saving(nodes) and tabs(nodes) == turned + Counter({title: 1})
    )
    assert requests[draft] == 0 and requests[path] == 1, requests

    key("w")
    left.title("Low tide · Mellow Next")
    reader.wait(lambda nodes: tabs(nodes) == turned)
    key("w")
    left.title("Lake journal · Mellow Next")
    reader.control("Lake journal", role.PAGE_TAB, reader.selected)
    reader.wait(lambda nodes: tabs(nodes) == others)
    print(
        "A page changed its title while New tab was saving. "
        "The window kept painting and the title was saved afterwards."
    )


def exercise_held_switch(reader, left, right, base, root, requests, turn):
    # The page behind a waiting editor rewrites its history entry and then
    # leaves for another host. Until the journal is free, no window may show
    # the next address, title or page. Afterwards both show the last one.
    (sender,) = (root / "db-1").glob("*.sqlite")
    (peer,) = (root / "db-2").glob("*.sqlite")
    app = " · Mellow Next"
    old, passing, final, opened = "Ferry dock", "Boarding", "Marble Ridge", "Later address"
    entry = "Search or enter an address"
    here = "Address and search · HTTP · " + base.partition("://")[2]
    there = here.replace("127.0.0.1", "localhost")
    assert there != here, base
    role = reader.roles

    def named(nodes, kind):
        return Counter(name for name, found, _ in nodes if found == kind)

    def saving(nodes):
        return any(
            name == SAVING and bits & (1 << reader.showing) for name, _, bits in nodes
        )

    def page_color():
        # Beside the editor. Its shade tints the page, so compare, don't match.
        x = left.get()["rect"]["x"] + WIDTH - 40
        return checked("grim", "-g", f"{x},400 1x1", "-t", "ppm", "-")[-3:]

    turn.clear()
    waits = requests["/wait-for-review"]
    key("t", value=base + "/ferry")
    left.title(old + app)
    wait("the page waiting to leave", lambda: requests["/wait-for-review"] > waits)
    # The peer lists the tab without loading a page, so it only shows what
    # this window published.
    nodes = reader.wait(lambda nodes: named(nodes, role.PAGE_TAB)[old] == 1)
    lake = named(nodes, role.PAGE_TAB)["Lake journal"]
    right.focus()
    key("Page_Down", shift=True)

    def listed(nodes):
        tabs, buttons = named(nodes, role.PAGE_TAB), named(nodes, role.BUTTON)
        return (
            tabs[old] == 2
            and tabs["Lake journal"] == lake + 1
            and buttons[here] == 1
            and not buttons[there]
        )

    reader.wait(listed)
    left.focus()
    key("t")
    reader.control(entry, role.ENTRY, reader.focused)
    checked("wtype", "-d", "6", base + "/detour", "-s", "80")
    saved = journal_ops(sender, own=True)
    ridge = requests["/ridge"]
    with busy_journal(sender):
        deadline = time.monotonic() + HELD_LIMIT

        def remaining():
            return max(0, deadline - time.monotonic())

        checked("wtype", "-k", "Return", "-s", "80")
        try:
            reader.wait(saving, seconds=SAVING_LIMIT)
        except TimeoutError as error:
            raise AssertionError(
                f"The New tab editor did not show {SAVING} while the journal was locked."
            ) from error
        shown = page_color()
        turn.set()
        try:
            wait_for(lambda: requests["/ridge"] > ridge, seconds=remaining())
        except TimeoutError as error:
            raise AssertionError(
                "The page did not leave for another host while the journal was locked."
            ) from error
        # Long enough for a window to draw an address it should not have yet.
        time.sleep(0.5)
        nodes = reader.wait(saving, seconds=remaining())
        tabs, buttons = named(nodes, role.PAGE_TAB), named(nodes, role.BUTTON)
        assert tabs[old] == 2 and not (tabs[passing] or tabs[final] or tabs[opened]), tabs
        assert not buttons[there], "The next address was shown before it was saved."
        assert left.get()["name"] == old + app, left.get()["name"]
        assert page_color() == shown, "The next page was drawn while the old address was still shown."
        assert journal_ops(sender, own=True) == saved
        assert time.monotonic() < deadline, "The checks ran past the held-save deadline."

    def published(nodes):
        tabs = named(nodes, role.PAGE_TAB)
        return (
            not saving(nodes)
            and tabs[final] == tabs[opened] == 2
            and not (tabs[old] or tabs[passing])
        )

    left.title(opened + app)
    reader.wait(published)
    wait(
        "the switch in the peer's journal",
        lambda: journal_ops(sender, own=True) <= journal_ops(peer),
    )
    # An older address or title applied late would replace the last one.
    time.sleep(0.3)
    reader.wait(published, seconds=3)

    key("w")
    left.title(final + app)
    reader.wait(
        lambda nodes: named(nodes, role.BUTTON)[there] == 1
        and not named(nodes, role.BUTTON)[here]
    )
    # The last tab of the peer's list is the one that left. Opening it there
    # loads the address this window published.
    right.focus()
    key("9")
    right.title(final + app)
    reader.wait(lambda nodes: named(nodes, role.BUTTON)[there] == 2)
    right.pixel(PLUM)
    assert requests["/ridge"] == ridge + 2, requests
    assert requests["/ferry"] == 1 and not requests["/ferry?boarding"], requests

    left.focus()
    key("w")
    left.title("Lake journal" + app)
    reader.wait(lambda nodes: not named(nodes, role.PAGE_TAB)[final])
    right.focus()
    key("Page_Up", shift=True)
    reader.wait(lambda nodes: named(nodes, role.PAGE_TAB)["Lake journal"] == lake)
    left.focus()
    reader.control("Lake journal", role.PAGE_TAB, reader.selected)
    print(
        "A page left for another host while New tab was saving. Both windows "
        "kept the old address, title and page, then showed the final address, title and page."
    )


def exercise_sidebar_reader(reader, left, right, base, root, requests, turn):
    role = reader.roles

    def button(name):
        reader.control(name, role.BUTTON, reader.focused)

    def selected(name):
        reader.control(name, role.PAGE_TAB, reader.selected)

    def tab_menu():
        checked("wtype", "-M", "shift", "-k", "F10", "-m", "shift")
        button("Add to Essentials")

    left.focus()
    key("n", shift=True, value="Coast")
    reader.control("Switch Space · Coast", role.BUTTON)
    selected("Coast")
    key("t", value=base + "/lake")
    left.title("Lake journal · Mellow Next")
    selected("Lake journal")
    exercise_pending_new_tab(reader, left, base, root, requests, turn)
    exercise_held_switch(reader, left, right, base, root, requests, turn)
    key("n", value="Trail folder")
    reader.control("Trail folder, expanded", role.TREE_ITEM)
    key("t", value="> folder menu")
    button("Collapse folder")
    checked("wtype", "-k", "Return")
    reader.control("Trail folder, collapsed", role.TREE_ITEM)
    reader.invoke("Trail folder, collapsed")
    reader.control("Trail folder, expanded", role.TREE_ITEM)

    key("t")
    reader.control("Search or enter an address", role.ENTRY, reader.focused)
    checked("wtype", "-d", "20", "lake", "-s", "100", "-k", "Down")
    button("Lake journal")
    checked("wtype", "-k", "Escape")
    key("comma")
    button("Appearance")
    checked("wtype", "-k", "Down")
    button("Start page artwork")
    checked("wtype", "-k", "Escape")

    right.focus()
    key("Page_Down", shift=True)
    key("1")
    right.title("Lake journal · Mellow Next")
    exercise_pending_rename(reader, left, right, root, "Lake journal")
    exercise_open_rename(reader, left, right, root, "Lake journal")
    left.focus()
    tab_menu()
    checked("wtype", "-k", "End", "-s", "80", "-k", "Up")
    button("Mute tab")

    # Moving the tab removes the two split commands above Mute. Enter must
    # still mute the tab, never run Close tab at the old end of the list.
    right.focus()
    tab_menu()
    checked("wtype", "-k", "Return")
    reader.control("Move back to tabs", role.BUTTON)
    left.focus()
    button("Mute tab")
    checked("wtype", "-k", "Return")
    selected("Lake journal, muted")
    left.title("Lake journal · Mellow Next")
    right.title("Lake journal · Mellow Next")

    # Returning to Coast shows the same Essential without another click.
    # A peer close must keep its draft in this Space, even after it was
    # explicitly selected in Personal.
    checked("wtype", "-s", "100", "-d", "20", DRAFT)
    left.pixel(GREEN)
    key("Page_Up", shift=True)
    reader.control("Switch Space · Personal", role.BUTTON)
    key("1")
    left.pixel(GREEN)
    key("Page_Down", shift=True)
    selected("Coast")
    left.pixel(GREEN)
    right.focus()
    key("w")
    right.title(EMPTY)
    left.title(EMPTY)
    left.pixel(GREEN)
    left.focus()
    key("t")
    checked("wtype", "-d", "20", "> recovered")
    reader.control("Recovered · Lake journal", role.BUTTON)
    checked("wtype", "-k", "Return")
    left.pixel(GREEN)

    # A floating Sway window can draw client-side caption buttons.
    if not os.getenv("SWAYSOCK"):
        return
    from wayland_test import sway

    assert sway(f"[pid={left.pid}] floating enable")[0]["success"]
    left.focus()
    # A page with an edit makes Close window open the confirmation instead
    # of quitting. Neither half of either activation may reach the textarea.
    key("t", value=base + "/caption")
    left.title("Caption ready · Mellow Next")
    checked("wtype", "-k", "q")
    left.title("Caption check · Mellow Next")
    for press in ("space", "Return"):
        reader.control("Close window", role.BUTTON)
        reader.grab_focus("Close window")
        button("Close window")
        checked("wtype", "-k", press)
        button("Keep browsing")
        checked("wtype", "-k", "Escape")
        left.title("Caption check · Mellow Next")
    checked("wtype", "-k", "x")
    left.title("Page keys 0 · Mellow Next")


def exercise_reader(root, mixed, *, webkit=False, ladybird=False):
    from reader_test import ScreenReader

    turn = Event()
    with (
        site(webkit=webkit, leave_page=turn) as (base, visits, requests),
        private_display(root, 2, WIDTH) as (start, db),
    ):
        reader = ScreenReader(start, root)
        shell = shell_environment(base, ladybird)
        if not (webkit or ladybird):
            # Exercise the client-side controls normally hidden on tiling desktops.
            shell["XDG_CURRENT_DESKTOP"] = "Openbox"
        clients = []
        for i in (1, 2):
            process = start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
                env=shell if i == 1 else None,
            )
            wait("window layout", lambda expected=i: len(windows(APP_ID)) == expected)
            clients.append(process)
        left, right = map(Window, clients)
        left.focus()
        time.sleep(0.35)
        start_password_setup()
        type_password()
        type_password()
        child = protected_space(left)
        if webkit:
            default_engine(False, webkit=True)
        key("t", value=base + "/reader")
        child.pixel(BLUE, x=600)
        if mixed:
            choose_engine(True)
            child.pixel(GECKO, x=600)
        if ladybird:
            renderer = Path(shell["MELLOW_LADYBIRD"]).resolve()
            assert len(renderer_children(clients[0], renderer)) == 1
            assert not renderer_children(clients[1], renderer)
        reader.read("Save marker")
        reader.invoke("Save marker")
        reader.read("Saved locally")
        checked("wtype", "-k", "Tab")
        reader.read("Another island")
        reader.grab_focus("Public")
        reader.read("Public")
        reader.invoke("Public")
        reader.read("Public", checked=False)
        reader.invoke("Public")
        reader.read("Public")
        reader.grab_focus("Another island")
        reader.read("Another island")
        key("l")
        reader.covered()
        checked("wtype", "-k", "Escape")
        reader.read("Another island")
        key("Page_Up", shift=True)
        left.title(EMPTY)
        reader.covered()
        key("Page_Down", shift=True)
        left.title(PROTECTED_TITLE)
        reader.read("Another island")
        key("l", shift=True)
        # Activating the checkbox edited the document.
        reader.control("Keep browsing", reader.roles.BUTTON, reader.focused)
        checked("wtype", "-k", "Right")
        reader.control("Lock Space", reader.roles.BUTTON, reader.focused)
        checked("wtype", "-k", "Return")
        wait("protected lock", no_protected_view)
        reader.covered()
        right.title(EMPTY)
        if ladybird:
            wait("helper exit", lambda: not renderer_children(clients[0], renderer))
        assert visits == {"/reader": 2 if mixed else 1}, visits
        if not (webkit or ladybird):
            exercise_sidebar_reader(reader, left, right, base, root, requests, turn)
        print("AT-SPI read the page and followed keyboard focus.")
        print("Opening Finder, switching Spaces and locking the Space removed the page from AT-SPI.")


def exercise_preedit(root, mixed, *, webkit=False, ladybird=False):
    binary = ROOT / "target/debug/examples/smoke-ime"
    assert binary.is_file(), "Build the smoke-ime example first."
    with (
        site(webkit=webkit) as (base, visits, _),
        private_display(root, 2, WIDTH) as (start, db),
    ):
        ime = start("ime", binary, root, stdin=sp.PIPE)
        clients = []
        shell = shell_environment(base, ladybird)
        for i in (1, 2):
            process = start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
                env=shell if i == 1 else None,
            )
            wait("window layout", lambda expected=i: len(windows(APP_ID)) == expected)
            clients.append(process)
        left, right = map(Window, clients)
        left.focus()
        if mixed or webkit:
            default_engine(mixed, webkit=webkit)
        key("t", value=base + "/preedit")
        left.pixel(GECKO if mixed else BLUE)
        left.title("Preedit · Mellow Next")
        time.sleep(0.35)

        def step(action, shade):
            ime.stdin.write((action + "\n").encode())
            ime.stdin.flush()
            left.pixel(shade)
            assert ime.poll() is None

        step("initial", "617db6")
        left.title("Edits 1/0 · Mellow Next")
        step("convert", "743da0")
        step("commit", "297655")
        left.title("Edits 1/1 · Mellow Next")
        step("initial", "b6494f")
        step("cancel", "297655")
        left.title("Edits 2/2 · Mellow Next")
        step("initial", "b6494f")
        step("latin", "48a8be")
        left.title("Edits 3/3 · Mellow Next")
        step("initial", "994494")
        # Opening Finder keeps the text already visible on the page. A late
        # result for that old composition cannot become a fresh insertion.
        key("l")
        time.sleep(0.25)
        checked("wtype", "-k", "Escape", "-s", "200")
        left.title("Edits 4/4 · Mellow Next")
        left.pixel("994494")
        step("latin", "994494")
        # Mellow consumes Ctrl+C. The page should receive both halves of
        # the next keystroke without a stray release for the shortcut.
        key("c")
        checked("wtype", "-s", "160", "b")
        left.pixel("617448")
        left.title("Released b · Mellow Next")
        right.title(EMPTY)
        assert visits == {"/preedit": 1}, visits
        if ladybird:
            renderer = Path(shell["MELLOW_LADYBIRD"]).resolve()
            assert len(renderer_children(clients[0], renderer)) == 1
            assert not renderer_children(clients[1], renderer)
        print("Preedit, conversion, cancellation, focus change and single commits passed.")


def exercise_login(root, mixed):
    with (
        site() as (base, visits, requests),
        private_display(root, 2, WIDTH) as (start, db),
    ):
        clients = []
        for i in (1, 2):
            process = start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )
            wait("window layout", lambda expected=i: len(windows(APP_ID)) == expected)
            clients.append(process)
        left, right = map(Window, clients)
        time.sleep(0.35)
        left.focus()
        if mixed:
            default_engine(True)
        color = GECKO if mixed else BLUE
        key("t", value=base + "/practice")
        left.pixel(color)
        left.title("Field notebook · Mellow Next")
        right.title(EMPTY)

        def capture(name):
            if output := os.environ.get("MELLOW_LOGIN_SCREENS"):
                folder = Path(output)
                folder.mkdir(parents=True, exist_ok=True)
                pos = left.get()["rect"]["x"]
                checked("grim", "-g", f"{pos},0 {WIDTH}x760", folder / f"{name}.png")

        time.sleep(0.35)
        key("p", shift=True)
        time.sleep(0.22)
        capture("site")
        checked("wtype", "-k", "Down", "-s", "90", "-k", "Return", "-s", "240")
        capture("typing")
        # An identical URL and origin aren't enough after a reload.
        key("r")
        wait("same-address reload", lambda: visits["/practice"] == 2)
        time.sleep(0.35)
        left.pixel(color)
        checked("wtype", "-d", "12", "moorhen", "-s", "200")
        left.pixel(color)
        checked("wtype", "-k", "Escape", "-s", "150")
        key("p", shift=True)
        checked(
            "wtype", "-s", "120", "-k", "Down", "-s", "90", "-k", "Return", "-s", "240"
        )
        # Simulate leaving for a local password manager and returning. No
        # test contacts a vault, writes to the clipboard or submits a form.
        right.focus()
        time.sleep(0.24)
        left.focus()
        checked("wtype", "-s", "180", "-d", "12", "moorhen")
        left.pixel("9162c3")
        checked("wtype", "-k", "Tab", "-s", "95", "-d", "14", "river5")
        left.pixel(GREEN)
        capture("filled")
        # A regular note field is outside the sign-in target. Check that
        # input is withheld, then prove the textarea really had focus.
        checked("wtype", "-k", "Tab", "-s", "150", "-d", "12", "sample", "-s", "240")
        left.pixel(GREEN)
        capture("notes")
        checked("wtype", "-k", "Escape", "-s", "160", "-d", "12", "notes")
        left.pixel(PLUM)
        checked("wtype", "-M", "shift", "-k", "Tab", "-m", "shift", "-s", "190")
        key("p", shift=True)
        checked(
            "wtype", "-s", "120", "-k", "Down", "-s", "90", "-k", "Return", "-s", "240"
        )
        assert visits == {"/practice": 2}, visits
        right.focus()
        key("1")
        right.title("Field notebook · Mellow Next")
        right.pixel(color)
        # A change made elsewhere must still load on the original device.
        # It is never the target of an outstanding sign-in.
        key("l", value=base + "/another")
        right.pixel(PLUM)
        left.pixel(PLUM)
        left.focus()
        checked("wtype", "-s", "200", "-d", "12", "turnstone", "-s", "230")
        left.pixel(PLUM)
        capture("paused")
        checked("wtype", "-k", "Escape", "-s", "160", "-d", "12", "notes")
        left.pixel(GREEN)
        assert not any(
            word in route
            for word in ("moorhen", "river5", "turnstone")
            for route in requests
        ), requests
        assert visits == {"/practice": 3, "/another": 2}, visits
        print(
            "Typing resumed after a focus change and paused on reload or peer navigation."
        )


def exercise_capture(root, mixed):
    binary = helper_binary(mixed)
    child_env = {"MELLOW_CEF_OSR": os.environ["MELLOW_CEF_OSR"]}
    modes = [
        ("MELLOW_CEF_OSR", "--use-fake-device-for-media-stream"),
    ]
    gecko = os.environ.get("MELLOW_GECKO", str(BIN / "gecko/firefox"))
    if mixed or Path(gecko).is_file():
        modes.append(("MELLOW_GECKO", ""))
        child_env["MELLOW_GECKO"] = gecko
    # Wrap every available helper, including a peer that may still use the
    # platform default. No host camera, microphone, audio session or portal.
    for name, flag in modes:
        launcher = Path(child_env[name]).resolve(strict=True)
        setup = ""
        if name == "MELLOW_GECKO":
            setup = """prefs="$MELLOW_HOST_HOME/profile/user.js"
test -f "$prefs" && test ! -L "$prefs" || exit 1
cat >>"$prefs" <<'PREFS'

user_pref("media.navigator.streams.fake", true);
user_pref("media.navigator.permission.fake", true);
PREFS
"""
        wrapper = root / ("test-capture-" + name)
        wrapper.write_text(f"""#!/bin/sh
set -eu
{setup}exec bwrap --die-with-parent --ro-bind / / --dev /dev --tmpfs /run --unshare-ipc --unshare-pid --proc /proc \\
  --bind "$MELLOW_HOST_HOME" "$MELLOW_HOST_HOME" --setenv LD_LIBRARY_PATH {shlex.quote(str(launcher.parent))} \\
  {shlex.quote(str(launcher))} {flag} "$@"
""")
        wrapper.chmod(0o700)
        child_env[name] = str(wrapper)
    with site() as (base, visits, _), private_display(root, 2, WIDTH) as (start, db):

        def launch(i):
            return start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
                env={**os.environ, **child_env},
            )

        first = launch(1)
        wait("first browser", lambda: len(windows(APP_ID)) == 1)
        second = launch(2)
        wait("peer", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)

        def label(text):
            left.title(f"{text} · Mellow Next")

        def enter():
            checked("wtype", "-s", "180", "-k", "Return", "-s", "120")

        def panel(choice):
            key("m", shift=True)
            steps = ["-k", "Down", "-s", "100"] * choice
            checked("wtype", "-s", "180", *steps, "-k", "Return", "-s", "180")

        left.focus()
        time.sleep(0.25)
        if mixed:
            default_engine(True)
        color = GECKO if mixed else BLUE
        key("t", value=base + "/call")
        left.pixel(color)
        label("River call")
        right.title(EMPTY)
        enter()
        label("Blocked NotAllowedError")
        print("Unarmed capture blocked")

        def ask():
            panel(1)
            enter()
            label("Checking devices")
            time.sleep(0.22)

        ask()
        panel(0)
        label("Blocked NotAllowedError")
        print("The initial keyboard choice is Block")
        ask()
        panel(1)
        label("In call")
        right.title(EMPTY)
        print("One deliberate approval opened both synthetic streams")
        enter()
        label("Call ended")
        enter()
        label("Blocked NotAllowedError")
        ask()
        panel(1)
        label("In call")
        key("t", value=base + "/ridge")
        left.title("Marble Ridge · Mellow Next")
        left.pixel(PLUM)
        panel(1)
        time.sleep(0.35)
        left.title("Marble Ridge · Mellow Next")
        left.pixel(PLUM)
        assert visits["/call"] == 1, visits
        key("Tab")
        label("River call")
        wait("new load after explicit selection", lambda: visits["/call"] == 2)
        enter()
        label("Blocked NotAllowedError")
        print(
            "Stopping an offscreen call preserved its tab and left its neighbor alone"
        )
        ask()
        panel(1)
        label("In call")

        # The test wrapper has a PID namespace. Only follow its monitor and
        # reaper, then pin the actual helper before stopping its UI.
        bwrap = Path(shutil.which("bwrap")).resolve(strict=True)
        parent = first
        for _ in range(3):
            direct = renderer_children(parent, binary)
            if direct:
                break
            (child,) = renderer_children(parent, bwrap)
            parent = SimpleNamespace(pid=child)
        (pid,) = renderer_children(parent, binary)
        argv = Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
        if mixed:
            profile = Path(os.fsdecode(argv[argv.index(b"--profile") + 1]))
            assert 'user_pref("media.navigator.streams.fake", true)' in (
                profile / "user.js"
            ).read_text()
        else:
            assert b"--use-fake-device-for-media-stream" in argv
        with suspended(parent, binary, pid) as fd:
            ended = select.poll()
            ended.register(fd, select.POLLIN)
            panel(1)
            if not ended.poll(5800):
                raise RuntimeError(
                    "The capture process did not stop after consent was revoked"
                )
        assert visits["/call"] == 2
        # The failure is contained within the affected engine profile.
        right.focus()
        key("1")
        right.pixel(color)
        right.title("River call · Mellow Next")
        enter()
        right.title("Blocked NotAllowedError · Mellow Next")
        print(
            "A suspended capture helper stopped. The other browser had no permission."
        )


def exercise_dialogs(root, mixed):
    with (
        site() as (base, visits, _),
        private_display(root, 2, WIDTH) as (start, db),
    ):

        def launch(i):
            return start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )

        first = launch(1)
        wait("first browser", lambda: len(windows(APP_ID)) == 1)
        second = launch(2)
        wait("peer", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)
        time.sleep(0.35)
        left.focus()
        if mixed:
            default_engine(True)
        key("t", value=base + "/questions")
        background = GECKO if mixed else BLUE
        left.pixel(background, x=810)
        left.title("Trail notes · Mellow Next")
        right.title(EMPTY)

        def ask(character):
            checked("wtype", "-s", "180", "-k", character)

            # Sample only the scrim at the far side of the card. The text
            # and site name are entirely within the browser-controlled panel.
            def pending():
                x = left.get()["rect"]["x"] + 810
                color = checked("grim", "-g", f"{x},145 1x1", "-t", "ppm", "-")[-3:]
                return all(
                    abs(actual - (base * 173 + tint * 82) / 255) <= 2
                    for actual, base, tint in zip(
                        color, bytes.fromhex(background), (13, 16, 35), strict=True
                    )
                )

            wait("page question", pending)
            time.sleep(0.31)

        def answered(name):
            left.title(f"{name} · Mellow Next")
            left.pixel(background, x=810)
            assert visits["/questions"] == 1, visits
            right.title(EMPTY)

        ask("a")
        checked("wtype", "-k", "Return")
        answered("Dismissed")
        ask("c")
        checked("wtype", "-k", "Return")
        answered("Declined")
        ask("c")
        checked("wtype", "-k", "Tab", "-s", "65", "-k", "Return")
        answered("Accepted")
        ask("p")
        checked("wtype", "-d", "30", "Willow pass", "-s", "60", "-k", "Return")
        answered("Updated")
        ask("p")
        checked("wtype", "-d", "22", "Will not send", "-k", "Escape")
        answered("Canceled")
        print(
            "Each alert, confirmation and prompt reply returned to the requesting tab."
        )
        checked("wtype", "-s", "160", "-k", "b")
        answered("Active")
        ask("p")
        key("l")
        checked("wtype", "-s", "230", "-k", "Escape")
        answered("Canceled")
        checked("wtype", "-s", "160", "-k", "b")
        answered("Active")
        ask("p")
        key("t", value=base + "/ridge")
        left.title("Marble Ridge · Mellow Next")
        key("1")
        answered("Canceled")
        print(
            "Opening the address field or switching tabs cancelled the pending dialog."
        )
        ask("p")
        right.focus()
        key("1")
        right.title("Trail notes · Mellow Next")
        key("w")
        wait("remote closure", lambda: left.get()["name"] != "Canceled · Mellow Next")
        left.focus()
        key("t", value=base + "/lake")
        left.title("Lake journal · Mellow Next")
        assert visits["/questions"] == 2, visits
        print("The peer closed the tab during a prompt. Fresh navigation still works.")


def exercise_address_close(root, mixed):
    with (
        site() as (base, visits, requests),
        private_display(root, 2, WIDTH) as (start, db),
    ):

        def launch(i):
            return start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )

        first = launch(1)
        wait("first browser", lambda: len(windows(APP_ID)) == 1)
        second = launch(2)
        wait("peer", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)
        time.sleep(0.35)
        left.focus()
        if mixed:
            default_engine(True)
        color = GECKO if mixed else BLUE

        # Tab B keeps a visible local draft; Tab A is split beside it.
        key("t", value=base + "/lake")
        left.title("Lake journal · Mellow Next")
        left.pixel(color)
        checked("wtype", "-s", "180", "-d", "20", DRAFT)
        left.pixel(GREEN)
        key("t", value=base + "/ridge")
        left.title("Marble Ridge · Mellow Next")
        left.pixel(PLUM)
        key("s", shift=True, value="lake")
        left.title("Marble Ridge · Mellow Next")
        left.pixel(PLUM, x=375)
        left.pixel(GREEN, x=775)

        right.focus()
        key("2")
        right.title("Marble Ridge · Mellow Next")
        right.pixel(PLUM, x=375)
        right.pixel(color, x=775)

        # Leave Ctrl+L open on A with a new address, then close A from the peer.
        left.focus()
        key("l")
        checked("wtype", "-s", "90", "-d", "6", base + "/finished", "-s", "80")
        assert visits["/finished"] == 0, visits

        right.focus()
        key("w")
        right.title("Lake journal · Mellow Next")
        right.pixel(color)
        left.title("Lake journal · Mellow Next")

        # Submitting the stale address must open a fresh tab and leave B intact.
        left.focus()
        checked("wtype", "-s", "80", "-k", "Return")
        left.title("Trail guide · Mellow Next")
        left.pixel("da884a")
        key("1")
        left.title("Lake journal · Mellow Next")
        left.pixel(GREEN)
        key("2")
        left.title("Trail guide · Mellow Next")
        left.pixel("da884a")
        right.title("Lake journal · Mellow Next")
        right.pixel(color)
        assert visits == {"/lake": 2, "/ridge": 2, "/finished": 1}, visits
        # A failed page has no live engine to navigate. Its first address
        # write fails, then the user finishes the address and retries.
        right.focus()
        binary = helper_binary(mixed)
        (pid,) = renderer_children(second, binary)
        with suspended(second, binary, pid) as fd:
            signal.pidfd_send_signal(fd, signal.SIGKILL)
        wait("renderer exit", lambda: pid not in renderer_children(second, binary))
        right.pixel(color, different=True)
        (path,) = (root / "db-2").glob("*.sqlite")
        with closing(sqlite3.connect(path, isolation_level=None)) as db2:
            db2.execute(
                "CREATE TRIGGER smoke_reject BEFORE INSERT ON journal "
                "BEGIN SELECT RAISE(FAIL, 'test write failure'); END"
            )
            key("l", value=base + "/lake?w")
            checked("wtype", "-s", "240", "est", "-s", "80")
            db2.execute("DROP TRIGGER smoke_reject")
        checked("wtype", "-k", "Return")
        right.title("West shore · Mellow Next")
        right.pixel(color)
        assert not requests["/lake?w"] and visits["/lake?west"] == 1, visits
        left.pixel("da884a")
        print(
            "After a peer closed one pane, the address opened in a new tab and the other pane kept its draft."
        )

        # A live page moves first and saves its address afterwards. Only this
        # device's journal rejects the write, so the peer keeps Trail guide.
        before = visits.copy()
        left.focus()
        (path,) = (root / "db-1").glob("*.sqlite")
        with closing(sqlite3.connect(path, isolation_level=None)) as db1:
            db1.execute(
                "CREATE TRIGGER smoke_reject BEFORE INSERT ON journal "
                "BEGIN SELECT RAISE(FAIL, 'test write failure'); END"
            )
            key("l", value=base + "/ridge")
            left.pixel(PLUM)
            # The same journal takes the peer's changes, so the peer stays
            # idle until the trigger is gone. The row keeps the saved page.
            time.sleep(0.4)
            assert left.get()["name"] == "Trail guide · Mellow Next", left.get()
            assert right.get()["name"] == "West shore · Mellow Next", right.get()

            # Both Copy commands use only this test's private display.
            def copied_address():
                return sp.run(
                    ["wl-paste", "--no-newline"], capture_output=True, timeout=4, check=False,
                ).stdout

            key("l")
            key("a")
            key("c")
            editor = wait_for(copied_address)
            checked("wtype", "-k", "Escape", "-s", "150")
            checked("wl-copy", "--clear")
            wait_for(lambda: not copied_address())
            # The tab menu starts with Essentials, Duplicate, Copy address.
            checked("wtype", "-M", "shift", "-k", "F10", "-m", "shift",
                    "-s", "200", "-k", "Down", "-k", "Down", "-k", "Return")
            tab = wait_for(copied_address)
            assert tab == editor == (base + "/ridge").encode(), (tab, editor)
            db1.execute("DROP TRIGGER smoke_reject")
        right.focus()
        key("2")
        right.title("Trail guide · Mellow Next")
        right.pixel("da884a")
        key("w")
        right.title("West shore · Mellow Next")
        right.pixel(color)
        left.title(EMPTY)
        left.pixel(PLUM)
        # Leaving and returning shows the kept document, not a stale frame.
        # Only a Recovered entry carries a page title among the commands.
        left.focus()
        key("1")
        left.title("West shore · Mellow Next")
        left.pixel(color)
        key("t", value="> marble ridge")
        left.title(EMPTY)
        left.pixel(PLUM)
        assert visits == before + Counter(
            {"/ridge": 1, "/finished": 1, "/lake?west": 1}
        ), visits
        print(
            "A live page whose new address could not be saved stayed in Recovered after the other device closed its tab."
        )


def exercise_downloads(root, mixed, *, webkit=False):
    finish = Event()
    with (
        site(finish_download=finish, webkit=webkit) as (base, visits, requests),
        private_display(root, 2, WIDTH) as (start, db),
    ):

        def launch(i):
            home = root / f"home-{i}"
            config = home / ".config"
            config.mkdir(parents=True)
            folder = home / "Downloads"
            folder.mkdir()
            (config / "user-dirs.dirs").write_text(
                'XDG_DOWNLOAD_DIR="$HOME/Downloads"\n'
            )
            env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(config))
            return start(
                f"device-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
                env=env,
            ), folder

        first, files = launch(1)
        wait("first browser", lambda: len(windows(APP_ID)) == 1)
        second, other = launch(2)
        wait("peer window", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)
        time.sleep(0.35)
        left.focus()
        if mixed or webkit:
            default_engine(mixed, webkit=webkit)
        existing = files / "Trail notes.txt"
        existing.write_bytes(b"keep")
        key("t", value=base + "/files")
        left.pixel(GECKO if mixed else BLUE)
        left.title("Trail map · Mellow Next")

        def offer(count):
            checked("wtype", "-s", "350", "-k", "Return")
            wait("attachment request", lambda: requests["/report"] == count)
            time.sleep(0.55)
            assert requests["session"] == count, requests
            assert not list(other.iterdir())
            assert list(files.iterdir()) == [existing]
            left.title("Trail map · Mellow Next")
            key("j")

        offer(1)
        checked(
            "wtype",
            "-s",
            "180",
            "-k",
            "Up",
            "-s",
            "80",
            "-k",
            "Up",
            "-s",
            "80",
            "-k",
            "Return",
        )
        time.sleep(0.45)
        assert list(files.iterdir()) == [existing]
        print("No files written before confirmation or after cancellation.")

        key("r")
        wait("source reload", lambda: requests["/files"] == 2)
        left.pixel(GECKO if mixed else BLUE)
        offer(2)
        checked("wtype", "-s", "180", "-k", "Return")
        saved = files / "Trail notes (2).txt"
        time.sleep(0.25)
        key("q")
        left.title(QUIT_TITLE)
        assert not saved.exists()
        checked("wtype", "-s", "90", "-k", "Escape")
        left.title("Trail map · Mellow Next")
        finish.set()
        wait("second download saved", saved.is_file)
        assert saved.read_bytes() == TRAIL
        assert existing.read_bytes() == b"keep"
        assert set(files.iterdir()) == {existing, saved}
        assert requests["/report"] == 2 and requests["session"] == 2
        print(
            "Saved the original response with session cookies. Preserved an existing file."
        )

        right.focus()
        right.title(EMPTY)
        assert visits == Counter({"/files": 2})
        key("1")
        right.title("Trail map · Mellow Next")
        right.pixel(GECKO if mixed else BLUE)
        assert requests["/report"] == 2 and requests["/files"] == 3, requests
        assert not list(other.iterdir())
        left.focus()
        key("t", value="> downloads")
        checked("wtype", "-s", "190", "-k", "Up", "-s", "80", "-k", "Return")
        time.sleep(0.2)
        assert saved.read_bytes() == TRAIL and existing.read_bytes() == b"keep"
        print(
            "The peer receives only the source tab. Clearing the list keeps both files."
        )

        # An attachment can be the first response in a new tab. Do not
        # wait for a paint from a document that will never have one.
        key("t", value=base + "/report")
        wait("direct attachment", lambda: requests["session"] == 3)
        time.sleep(0.55)
        assert set(files.iterdir()) == {existing, saved}
        key("j")
        checked("wtype", "-s", "180", "-k", "Return")
        direct = files / "Trail notes (3).txt"
        wait("direct download", direct.is_file)
        assert direct.read_bytes() == TRAIL
        assert requests["/report"] == 3
        assert not list(other.iterdir())
        print("A direct attachment works in a new tab without visiting it on the peer.")


def exercise_storage(root, mixed, *, packaged_ubo=False):
    command = [BIN / "mellow-desktop"]
    if packaged_ubo:
        command = [BIN / "Mellow-Next", "--chromium-ubo"]
    with (
        site() as (base, visits, requests),
        private_display(root, 2, WIDTH) as (start, db),
    ):

        def launch(i, name):
            return start(
                name,
                *command,
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )

        first = launch(1, "first")
        wait("first browser", lambda: len(windows(APP_ID)) == 1)
        second = launch(2, "second")
        wait("peer window", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)
        time.sleep(0.35)
        left.focus()
        key("t", value=base + "/entry")
        left.pixel(BLUE)
        key("t", value=base + "/article")
        left.pixel(GREEN)
        assert requests["cookie"] == 1
        assert visits == Counter({"/entry": 1, "/article": 1})
        if packaged_ubo or os.environ.get("MELLOW_CEF_UBO"):
            key("t", value="> logger")
            wait("Chromium logger", lambda: left.logger_toolbar(245))
            checked("wtype", "-s", "90", "-k", "Escape")
            left.pixel(GREEN)
            assert visits == Counter({"/entry": 1, "/article": 1})
            print(
                "Chromium opened the uBlock Origin logger without navigating the tab."
            )
        right.focus()
        key("2")
        right.pixel(PLUM)
        assert requests["cookie"] == 1
        left.focus()

        def read_state(shade):
            path = "/article?state"
            before = visits[path]
            key("t", value=base + path)
            wait("read-only storage request", lambda: visits[path] == before + 1)
            left.pixel(shade)

        def close_last_isolated_tab():
            wait("isolated article icon", left.has_site_icon)
            key("w")
            wait("last isolated tab closed", lambda: not left.has_site_icon())

        def check_isolated(written):
            read_state(PLUM)
            key("t", value=base + "/entry?delta")
            left.pixel(written)
            read_state(ISOLATED_MARKER)

            key("w")
            left.pixel(written)
            key("w")
            left.pixel(PLUM)
            close_last_isolated_tab()
            key("t", value="> back to spaces")
            left.title("Loose stone · Mellow Next")
            left.pixel(GREEN)

            # Leaving without locking keeps the empty partition parked.
            key("t", value="> Delta")
            left.title("Delta · Isolated Space · Mellow Next")
            read_state(ISOLATED_MARKER)
            close_last_isolated_tab()
            key("t", value="> back to spaces")
            left.title("Loose stone · Mellow Next")
            left.pixel(GREEN)

        key("n", shift=True, value="Camera club")
        left.title(EMPTY)
        key("Page_Up", shift=True)
        left.pixel(GREEN)
        key("w")
        left.pixel(BLUE)
        key("w")
        left.title(EMPTY)
        key("Page_Down", shift=True)
        read_state(GREEN)
        print(
            "Two ordinary Spaces share local site data. The peer has a separate session."
        )

        key("t", value="> new isolated")
        checked("wtype", "-s", "150", "-d", "10", "Delta", "-s", "70", "-k", "Return")
        left.title("Delta · Isolated Space · Mellow Next")
        check_isolated(BLUE)
        print("An isolated Space starts clean, then shares data within its own tabs.")

        if mixed:
            choose_engine(True)
            left.pixel(PLUM)
            choose_engine(False)
            left.pixel(GREEN)
            print("Switching engines keeps each engine’s existing site data separate.")
            default_engine(True)
            key("t", value=base + "/entry")
            left.pixel(GECKO)
            read_state(GREEN)
            key("w")
            left.pixel(GECKO)
            key("w")
            left.pixel(GREEN)
            key("n", shift=True, value="Trail club")
            left.title(EMPTY)
            read_state(GREEN)
            key("t", value="> Delta")
            left.title("Delta · Isolated Space · Mellow Next")
            check_isolated(GECKO)
            key("w")
            left.title(EMPTY)
            default_engine(False)
            read_state(GREEN)
            print(
                "Gecko shares sign-ins across ordinary tabs and keeps isolated tabs separate."
            )

        key("q")
        first.wait(timeout=8)
        before = visits.copy()
        start("keyboard-restored", "wtype", "-k", "Escape", "-s", "3600000")
        time.sleep(0.25)
        first = launch(1, "restored")
        left = Window(first)
        left.focus()
        time.sleep(0.35)
        assert visits == before
        key("1")
        left.pixel(PLUM)
        assert visits == before + Counter({"/article?state": 1})
        print(
            "A restart restores the tab list without loading pages or retaining a test sign-in."
        )
        for window in (right, left):
            window.focus()
            key("q")
        first.wait(timeout=8)
        second.wait(timeout=8)


def marker_counts(requests):
    return sorted(
        count
        for k, count in requests.items()
        if isinstance(k, tuple) and k[0] == "marker"
    )


def exercise_profile_rollback(root, mixed):
    """Check the response to a newer version marker in a disposable profile."""
    with (
        site() as (base, visits, _),
        headless_display(root, WIDTH, keyring=True) as start,
    ):
        home = root / "managed"
        pointer = start(
            "pointer", ROOT / "target/debug/examples/smoke-pointer", root, stdin=sp.PIPE
        )
        wait("pointer seat", has_pointer)

        def launch(name):
            start("keyboard-" + name, "wtype", "-k", "Escape", "-s", "3600000")
            time.sleep(0.25)
            peer = start(name, BIN / "mellow-desktop", "--data", home)
            window = Window(peer)
            window.focus()
            time.sleep(0.4)
            return peer, window

        first, window = launch("initial")
        if mixed:
            default_engine(True)
        key("t", value=base + "/lake")
        window.pixel(GECKO if mixed else BLUE)
        key("q")
        assert first.wait(timeout=12) == 0
        name = "compatibility.ini" if mixed else "Mellow Chromium Version"
        marker, = home.rglob(name)
        future = b"[Compatibility]\nLastVersion=999.0.1_123/123\n" if mixed else b"999.0.1.1\n"
        marker.write_bytes(future)
        before = visits.copy()
        second, window = launch("older")
        key("1")

        def choice():
            frame = checked("grim", "-s", "2", "-")
            cells = sp.run(
                ["tesseract", "stdin", "stdout", "--psm", "11", "tsv"],
                input=frame, capture_output=True, timeout=6, check=True,
            ).stdout.decode().lower().splitlines()
            words = [row.split("\t") for row in cells[1:]]
            expected = "newergecko" if mixed else "newerchromium"
            text = re.sub("[^a-z]", "", "".join(w[-1] for w in words))
            if expected not in text or "chooseanengine" not in text:
                return None
            return next(
                (a for a, b in pairwise(words) if (a[-1], b[-1]) == ("choose", "an")),
                None,
            )

        item = wait_for(choice)
        assert marker.read_bytes() == future
        assert visits == before
        x, y, width, height = map(int, item[6:10])
        x = (x + width // 2) // 2
        y = (y + height // 2) // 2
        for action in (f"move {x} {y} {WIDTH} 760", "press", "release"):
            pointer.stdin.write((action + "\n").encode())
            pointer.stdin.flush()
            time.sleep(0.09)
        steps = ["-k", "Down", "-s", "65"] * (1 if mixed else 2)
        checked("wtype", "-s", "120", "-k", "Home", "-s", "80", *steps, "-k", "Return")
        window.pixel(BLUE if mixed else GECKO)
        assert visits["/lake"] == before["/lake"] + 1
        key("q")
        assert second.wait(timeout=12) == 0
        assert marker.read_bytes() == future
        print("The other engine opened the page once. The newer profile stayed closed.")


def exercise_device_sites(root, mixed, *, webkit=False, ladybird=False):
    with (
        site(webkit=webkit, secure=webkit or ladybird) as (base, visits, requests),
        headless_display(root, WIDTH, keyring=True) as start,
    ):
        home = root / "managed"
        shell = shell_environment(base, ladybird)

        def open_browser(name):
            start("keyboard-" + name, "wtype", "-k", "Escape", "-s", "3600000")
            time.sleep(0.25)
            peer = start(name, BIN / "mellow-desktop", "--data", home, env=shell)
            window = Window(peer)
            window.focus()
            time.sleep(0.4)
            return peer, window

        def open_store(window):
            key("t", value=base + "/field-check?save")
            window.pixel(GECKO if mixed else BLUE)
            key("t", value=base + "/field-check")
            window.pixel(GREEN)

        def open_separate(window):
            key("t", value="> orchard")
            window.title("Orchard · Isolated Space · Mellow Next")
            key("2")
            window.pixel(GREEN)

        first, window = open_browser("peer-1")
        if mixed or webkit:
            default_engine(mixed, webkit=webkit)
        open_store(window)
        key("n", shift=True, value="Camera club")
        window.title(EMPTY)
        key("t", value=base + "/field-check")
        window.pixel(GREEN)
        assert requests["cookie"] == 2
        assert marker_counts(requests) == [2]
        if ladybird:
            binary = Path(shell["MELLOW_LADYBIRD"]).resolve()
            main_profile = renderer_children(first, binary)
            assert len(main_profile) == 1
        key("t", value="> new isolated")
        checked("wtype", "-s", "150", "-d", "10", "Orchard", "-s", "70", "-k", "Return")
        window.title("Orchard · Isolated Space · Mellow Next")
        open_store(window)
        assert requests["cookie"] == 3
        if ladybird:
            assert len(renderer_children(first, binary) - main_profile) == 1
        key("l", shift=True)
        window.title("Loose stone · Mellow Next")
        window.pixel(GREEN)
        if ladybird:
            wait("isolated renderer exit", lambda: renderer_children(first, binary) == main_profile)
        open_separate(window)
        assert requests["cookie"] == 4
        assert marker_counts(requests) == [2, 2]
        if ladybird:
            assert len(list(home.rglob("ladybird-lab.lock"))) == 2
            assert not list(home.rglob("chromium*.lock"))
        if os.getenv("MELLOW_CEF_UBO") and not (mixed or webkit):
            stores = list(home.rglob("chromium-ubo.lock"))
            assert len(stores) == 2, stores
            assert not list(home.rglob("chromium.lock"))
            key("t", value="> logger")
            wait("isolated Chromium logger", lambda: window.logger_toolbar(245))
            checked("wtype", "-s", "90", "-k", "Escape")
            window.pixel(GREEN)
        key("t", value="> back to spaces")
        window.pixel(GREEN)
        key("q")
        assert first.wait(timeout=12) == 0
        assert len(site_owners(home)) == 2
        before = visits.copy()
        second, window = open_browser("peer-restored")
        assert visits == before
        key("1")
        window.pixel(GREEN)
        open_separate(window)
        assert requests["cookie"] == 6
        assert marker_counts(requests) == [3, 3]
        key("t", value="> site data")
        checked(
            "wtype",
            "-s",
            "160",
            "-k",
            "Return",
            "-s",
            "140",
            "-k",
            "Down",
            "-s",
            "110",
            "-k",
            "Return",
        )
        wait("forget isolated store", lambda: len(site_owners(home)) == 1)
        key("2")
        window.pixel(PLUM)
        key("l", shift=True)
        window.pixel(GREEN)
        key("q")
        assert second.wait(timeout=12) == 0
        third, window = open_browser("peer-3")
        key("1")
        window.pixel(GREEN)
        if webkit:
            binary = Path(shell["MELLOW_WEBKIT"]).resolve()
        elif not ladybird:
            binary = helper_binary(mixed)
        # Capture the ordinary helper before opening Orchard. Gecko can
        # still be flushing Orchard's storage when the Space locks.
        main_profile = renderer_children(third, binary)
        key("t", value="> orchard")
        window.title("Orchard · Isolated Space · Mellow Next")
        key("2")
        window.pixel(PLUM)
        assert len(site_owners(home)) == 1
        key("l", shift=True)
        window.pixel(GREEN)
        prior = requests["cookie"]
        wait("ordinary profile only", lambda: renderer_children(third, binary) == main_profile)
        start_password_setup()
        type_password()
        key("s")
        time.sleep(0.25)
        if path := os.environ.get("MELLOW_SITE_SCREEN"):
            checked("grim", path)
        type_password()
        window.title(PROTECTED_TITLE)
        open_store(window)
        assert len(site_owners(home)) == 2
        if ladybird:
            assert len(renderer_children(third, binary) - main_profile) == 1
        key("l", shift=True)
        window.pixel(GREEN)
        wait("protected renderer exit", lambda: renderer_children(third, binary) == main_profile)
        key("t", value="> protected space 1")
        type_password()
        window.title(PROTECTED_TITLE)
        key("2")
        window.pixel(GREEN)
        assert requests["cookie"] == prior + 2, requests
        assert marker_counts(requests) == [2, 3, 4], requests
        if ladybird:
            assert len(list(home.rglob("ladybird-lab.lock"))) == 2
            assert not list(home.rglob("chromium*.lock"))
        if os.getenv("MELLOW_CEF_UBO") and not (mixed or webkit):
            assert len(list(home.rglob("chromium-ubo.lock"))) == 1
            assert len(list(home.rglob("chromium.lock"))) == 1
            print("Clearing the isolated Chromium profile left the ordinary profile signed in.")
        # One of the restored tabs has been selected. Restarting its
        # stalled helper should wait for this Space's writer lease to end.
        # The ordinary profile must stay untouched throughout.
        def confirm_restart():
            wait(
                "protected stall warning",
                lambda: checked("grim", "-g", "550,140 1x1", "-t", "ppm", "-")[-3:].hex()
                in ("1e2029", "f8f9fc"),
            )
            key("r")
            checked("wtype", "-s", "120", "-k", "Down", "-s", "80", "-k", "Return")

        (old,) = renderer_children(third, binary) - main_profile
        before = visits.copy()
        with suspended(third, binary, old):
            confirm_restart()
            wait("old protected helper retired", lambda: old not in renderer_children(third, binary))
            window.pixel(GREEN)
        assert main_profile <= renderer_children(third, binary)
        assert visits == before + Counter({"/field-check": 1}), (before, visits)
        assert marker_counts(requests) == [3, 3, 4], requests
        print("Restarting a stalled tab kept the protected sign-in and loaded the page once.")

        key("t", value=base + "/field-check")
        window.pixel(GREEN)
        (saved,) = renderer_children(third, binary) - main_profile
        before = visits.copy()
        with suspended(third, binary, saved):
            confirm_restart()
            window.pixel(PLUM)
            both = renderer_children(third, binary)
            assert saved in both and len(both - main_profile) == 2
        if path := os.environ.get("MELLOW_RESTART_SCREEN"):
            key("t", value="> site data")
            time.sleep(0.35)
            checked("grim", path)
            checked("wtype", "-k", "Escape")
        key("2")
        window.pixel(GREEN)
        # Allow one full pulse interval in the recovered sibling.
        time.sleep(2.2)
        key("t", value=base + "/field-check")
        window.pixel(GREEN)
        key("3")
        window.pixel(PLUM)
        assert renderer_children(third, binary) == both
        assert visits == before + Counter({"/field-check": 2}), (before, visits)
        assert marker_counts(requests) == [3, 4, 5], requests
        key("q")
        assert third.wait(timeout=12) == 0
        print("Saving site data during setup kept the protected Space signed in.")
        print(
            "Two ordinary Spaces shared the saved sign-in. Locking preserved a separate sign-in in Orchard."
        )
        print(
            "Turning off saved site data for Orchard left the ordinary profile signed in across a restart."
        )


def exercise_persistent(root, mixed):
    with (
        site() as (base, visits, requests),
        private_display(root, 2, WIDTH) as (start, db),
    ):

        def launch(i, name):
            return start(
                name,
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )

        def configure(*, clear=False, cancel=False):
            key("t", value="> site data")
            steps = ["-k", "Down", "-s", "80"] if clear else []
            confirm = [] if cancel else ["-k", "Down", "-s", "80"]
            checked(
                "wtype",
                "-s",
                "150",
                *steps,
                "-k",
                "Return",
                "-s",
                "130",
                *confirm,
                "-k",
                "Return",
                "-s",
                "250",
            )
            if cancel:
                checked("wtype", "-k", "Escape", "-s", "100")

        def interval(days):
            key("t", value="> site data")
            down = ["-k", "Down", "-s", "80"]
            checked(
                "wtype",
                "-s",
                "150",
                *(down * 2),
                "-k",
                "Return",
                "-s",
                "180",
                *(down * {1: 2, 7: 3}[days]),
                "-k",
                "Return",
                "-s",
                "300",
                "-k",
                "Escape",
                "-s",
                "130",
            )

        def markers():
            return set((root / "db-1" / "sites").glob("*.owner"))

        first = launch(1, "first")
        wait("first browser", lambda: len(windows(APP_ID)) == 1)
        second = launch(2, "second")
        wait("peer window", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)
        time.sleep(0.35)
        left.focus()
        if mixed:
            default_engine(True)
        configure(cancel=True)
        assert not markers()
        configure()
        wait("saved generation", lambda: len(markers()) == 1)
        initial = markers().pop()
        key("t", value=base + "/stay")
        left.pixel(GECKO if mixed else BLUE)
        key("t", value=base + "/article")
        left.pixel(GREEN)
        assert requests["cookie"] == 1
        right.focus()
        key("2")
        right.pixel(PLUM)
        assert requests["cookie"] == 1
        assert not (root / "db-2" / "sites").exists()
        print("Saving site data is opt-in. The peer remains signed out.")

        left.focus()
        key("t", value="> new isolated")
        checked("wtype", "-s", "150", "-d", "10", "Orchard", "-s", "70", "-k", "Return")
        left.title("Orchard · Isolated Space · Mellow Next")
        configure()
        wait(
            "isolated generation",
            lambda: len(site_owners(root / "db-1")) == 2,
        )
        key("t", value=base + "/stay")
        left.pixel(GECKO if mixed else BLUE)
        key("t", value=base + "/article")
        left.pixel(GREEN)
        key("t", value="> back to spaces")
        left.title("Loose stone · Mellow Next")
        left.pixel(GREEN)

        def saved_count():
            return len(site_owners(root / "db-1"))

        start_password_setup()
        type_password()
        type_password()
        protected_space(left)
        configure(cancel=True)
        assert saved_count() == 2
        configure()
        wait("protected generation", lambda: saved_count() == 3)
        key("t", value=base + "/stay")
        left.pixel(GECKO if mixed else BLUE, x=420)
        key("t", value=base + "/article")
        left.pixel(GREEN, x=420)
        key("l", shift=True)
        wait("only ordinary windows", no_protected_view)
        left.pixel(GREEN)
        key("q")
        first.wait(timeout=12)
        before = visits.copy()
        start("keyboard-restored", "wtype", "-k", "Escape", "-s", "3600000")
        time.sleep(0.25)
        first = launch(1, "restored")
        left = Window(first)
        left.focus()
        time.sleep(0.5)
        assert visits == before
        key("2")
        left.pixel(GREEN)
        assert visits == before + Counter({"/article": 1})
        print(
            "No restored page fetched until selection. The correct account survived a full quit."
        )

        key("t", value="> protected space 1")
        type_password()
        protected_space(left)
        key("2")
        left.pixel(GREEN, x=420)
        configure(clear=True)
        wait("new protected profile", lambda: saved_count() == 3)
        key("2")
        left.pixel(PLUM, x=420)
        configure()
        wait("protected storage disabled", lambda: saved_count() == 2)
        key("l", shift=True)
        wait("ordinary windows restored", no_protected_view)
        left.pixel(GREEN)
        print(
            "A saved sign-in in the protected Space survived a restart. Clearing it left the ordinary sign-in intact."
        )
        if clock := os.getenv("MELLOW_TEST_CLOCK"):
            # Shift only this one shell. Helpers run with a clean environment
            # and the relay, second window and host clock stay untouched.
            left.focus()
            interval(7)
            left.pixel(GREEN)
            key("t", value="> orchard")
            left.title("Orchard · Isolated Space · Mellow Next")
            key("2")
            left.pixel(GREEN)
            interval(1)
            left.pixel(GREEN)
            old = (site_owners(root / "db-1") - markers()).pop()
            key("t", value="> back to spaces")
            left.pixel(GREEN)
            key("q")
            first.wait(timeout=12)
            start("keyboard-advanced", "wtype", "-k", "Escape", "-s", "3600000")
            time.sleep(0.25)
            before = visits.copy()
            first = start(
                "later",
                BIN / "mellow-desktop",
                "--data",
                root / "db-1",
                "--profile",
                db / "peer-1.mellow.json",
                env={
                    **os.environ,
                    "LD_PRELOAD": str(Path(clock).resolve(strict=True)),
                    "FAKETIME_DONT_FAKE_MONOTONIC": "1",
                    "FAKETIME": "+2d",
                },
            )
            left = Window(first)
            left.focus()
            time.sleep(0.45)
            assert old.exists() and markers() == {initial} and visits == before
            key("2")
            left.pixel(GREEN)
            key("t", value="> orchard")
            left.title("Orchard · Isolated Space · Mellow Next")
            wait("expired isolated site data", lambda: not old.exists())
            assert markers() == {initial} and saved_count() == 2
            assert visits == before + Counter({"/article": 1})
            key("2")
            left.pixel(PLUM)
            print(
                "After two simulated days, the one-day isolated store started clean. The seven-day ordinary sign-in survived."
            )
            key("t", value=base + "/stay")
            left.pixel(GECKO if mixed else BLUE)
            key("2")
            key("r")
            left.pixel(GREEN)
            key("t", value="> back to spaces")
            left.pixel(GREEN)

        configure(clear=True, cancel=True)
        assert markers() == {initial}
        left.pixel(GREEN)
        configure(clear=True)
        wait(
            "erased previous profile",
            lambda: not initial.exists() and len(markers()) == 1,
        )
        assert not initial.with_suffix("").exists()
        time.sleep(0.25)
        key("2")
        left.pixel(PLUM)
        key("t", value="> orchard")
        left.title("Orchard · Isolated Space · Mellow Next")
        key("2")
        left.pixel(GREEN)
        print(
            "Clearing ordinary site data leaves the saved isolated sign-in and both tab lists intact."
        )
        key("t", value="> back to spaces")
        left.pixel(PLUM)
        configure()
        wait("disabled storage", lambda: not markers())
        assert len(site_owners(root / "db-1")) == 1
        time.sleep(0.25)
        key("2")
        left.pixel(PLUM)
        assert not markers()
        for window in (right, left):
            window.focus()
            key("q")
        first.wait(timeout=12)
        second.wait(timeout=12)
        print("Disabling persistence removes only the selected account's site data.")


def exercise_stall(root, mixed):
    binary = helper_binary(mixed)
    with (
        site() as (base, visits, _requests),
        private_display(root, 2, WIDTH) as (start, db),
    ):

        def launch(i):
            return start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )

        first = launch(1)
        wait("first window", lambda: len(windows(APP_ID)) == 1)
        second = launch(2)
        wait("two windows", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)
        time.sleep(0.35)
        left.focus()
        key("t", value=base + "/ridge")
        left.pixel(PLUM)
        ridge = renderer_children(first, binary)
        if mixed:
            key("t", value=base + "/lake")
        else:
            (pid,) = ridge
            before = visits.copy()
            with suspended(first, binary, pid):
                key("t", value=base + "/lake")
                # Let the old unconditional startup deadline expire.
                time.sleep(31)
                assert visits == before
        left.pixel(BLUE)
        time.sleep(0.3)
        if mixed:
            choose_engine(True)
            left.pixel(GECKO)
        attached = renderer_children(first, binary)
        if not mixed:
            assert attached == ridge
        (pid,) = attached - ridge if mixed else attached
        key("s", shift=True, value="ridge")
        left.pixel(GECKO if mixed else BLUE, x=375)
        left.pixel(PLUM, x=775)
        key("2")
        checked("wtype", "-s", "150", "-d", "20", DRAFT)
        left.pixel(GREEN, x=375)

        def covered():
            x = left.get()["rect"]["x"] + 375
            color = checked("grim", "-g", f"{x},140 1x1", "-t", "ppm", "-")[-3:]
            return color.hex() in ("1e2029", "f8f9fc")

        with suspended(first, binary, pid):
            wait("stalled pane", covered)
            if mixed:
                left.pixel(PLUM, x=775)
            key("r")
            checked("wtype", "-s", "120", "-k", "Return", "-s", "100", "ignored")
            right.focus()
            key("1")
            right.pixel(PLUM, x=775)
            # Selecting a split on this peer starts both views. Wait for
            # the slower pane too before counting the restart requests.
            right.pixel(GECKO if mixed else BLUE, x=375)
            if mixed:
                key("l", value=base + "/lake?west")
                right.title("West shore · Mellow Next")
                right.pixel(BLUE, x=775)
            left.focus()
            if mixed:
                key("1")
                left.title("West shore · Mellow Next")
                left.pixel(BLUE, x=775)
                key("2")
            left.title("Lake journal · Mellow Next")
            assert covered()
            assert pid in renderer_children(first, binary)
        left.pixel(GREEN, x=375)
        checked("wtype", "-s", "160", "x")
        left.pixel("ffdddd", x=375)
        print("A stalled pane recovers its draft. The other browser stays usable.")

        before = visits.copy()
        with suspended(first, binary, pid):
            wait("second stall", covered)
            key("r")
            checked("wtype", "-s", "120", "-k", "Down", "-s", "80", "-k", "Return")
            if mixed:
                wait(
                    "stopped helper retired",
                    lambda: pid not in renderer_children(first, binary),
                )
            else:
                wait(
                    "fresh browser for one tab only",
                    lambda: len(renderer_children(first, binary)) == 2,
                )
                assert pid in renderer_children(first, binary)
            left.pixel(GECKO if mixed else BLUE, x=375)
        left.pixel(BLUE if mixed else PLUM, x=775)
        if not mixed:
            key("1")
            left.title("Marble Ridge · Mellow Next")
            key("w")
            wait(
                "retired session released",
                lambda: pid not in renderer_children(first, binary),
            )
        assert visits == before + Counter({"/lake": 1}), (before, visits)
        print("Restarting the stalled pane reloads only its saved address.")
        if not mixed:
            (pid,) = renderer_children(first, binary)
            before = visits.copy()
            with suspended(first, binary, pid):
                key("t", value=base + "/ridge")
                time.sleep(9)
                assert visits == before
                key("r")
                checked("wtype", "-s", "120", "-k", "Down", "-s", "80", "-k", "Return")
                wait(
                    "restart before the first frame",
                    lambda: len(renderer_children(first, binary)) == 2,
                )
                assert pid in renderer_children(first, binary)
                left.pixel(PLUM)
            key("1")
            left.title("Lake journal · Mellow Next")
            left.pixel(BLUE)
            assert visits == before + Counter({"/ridge": 1}), (before, visits)
            print("Restarting a tab before its first frame sends only one page request.")
        else:
            key("t", value=base + "/compare")
            left.pixel("1470d0", x=560, y=50)
            time.sleep(0.35)
            existing = renderer_children(first, binary)
            choose_pair()
            comparison_item(1)
            left.title("Compare engines · Mellow Next")
            for x in (480, 840):
                left.pixel("1470d0", x=x, y=50)
            time.sleep(0.4)
            (gecko,) = renderer_children(first, binary) - existing
            with suspended(first, binary, gecko):
                checked("wtype", "-k", "F11")
                wait("Chromium resized", lambda: visits["/observe/0/wide"])
                time.sleep(31)
                assert not visits["/observe/1/wide"], visits
                assert gecko in renderer_children(first, binary)
            wait("Gecko resumed", lambda: visits["/observe/1/wide"])
            # Replay stays paused, so the shell still dims both pages.
            left.pixel("1468c1", x=WIDTH + 180, y=50)
            checked("wtype", "-k", "F11")
            wait("both panes", lambda: all(visits[f"/observe/{i}/narrow"] for i in [0, 1]))
            assert visits["/compare"] == 3, visits
            checked("wtype", "-k", "Escape")
            left.pixel("1470d0", x=560, y=50)
            print("Both comparison panes recovered after a 31-second pause during a resize.")
        for window in (right, left):
            window.focus()
            key("q")
        first.wait(timeout=8)
        second.wait(timeout=8)


def exercise_web_inspector(left, right, base, visits):
    def inspector():
        # Require text in the live Elements and Styles panels, rather
        # than accepting an empty GTK split or the loading background.
        x = left.get()["rect"]["x"] + 251
        ppm = checked("grim", "-g", f"{x},465 607x198", "-t", "ppm", "-")
        pixels = ppm.split(b"\n", 3)[3]
        return sum(1 for c in pixels[2::3] if c < 120) > 400

    def full_height():
        left.pixel(BLUE, x=701, y=586)

    full_height()
    checked("wtype", "-s", "180", "-k", "F12")
    wait("docked Web Inspector", inspector)
    assert not tools_windows()
    key("i", shift=True)
    full_height()
    key("t", value="> developer tools")
    wait("Web Inspector from Finder", inspector)
    key("t", value=base + "/ridge")
    left.title("Marble Ridge · Mellow Next")
    left.pixel(PLUM)
    key("1")
    left.title("Lake journal · Mellow Next")
    full_height()
    assert visits == {"/lake": 1, "/ridge": 1}, visits
    right.title(EMPTY)
    print("Web Inspector closed on a tab switch. The other window never loaded the page.")


def exercise_tools(root, mixed, *, webkit=False):
    with (
        site(webkit=webkit) as (base, visits, _requests),
        private_display(root, 2, WIDTH) as (start, db),
    ):

        def launch(i):
            return start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )

        def ready():
            matching = tools_windows()
            if len(matching) != 1 or not matching[0]["focused"]:
                return False
            window = matching[0]
            if not window["name"].startswith("DevTools - ") or not window[
                "name"
            ].endswith("/lake"):
                return False
            # The bundled frontend paints a toolbar and tree, unlike the blank
            # native shell that appears when its bootstrap request is denied.
            x = window["rect"]["x"]
            ppm = checked("grim", "-g", f"{x + 1},1 455x188", "-t", "ppm", "-").split(
                b"\n", 3
            )[3]
            return sum(1 for c in ppm[::3] if c < 175) > 1600

        def closed():
            wait("DevTools closed", lambda: not tools_windows())
            wait("restored browser size", lambda: left.get()["rect"]["width"] == WIDTH)

        first = launch(1)
        wait("first window", lambda: len(windows(APP_ID)) == 1)
        second = launch(2)
        wait("two windows", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)
        time.sleep(0.35)
        left.focus()
        if webkit:
            default_engine(False, webkit=True)
        key("t", value=base + "/lake")
        left.title("Lake journal · Mellow Next")
        left.pixel(BLUE)
        time.sleep(0.25)
        if webkit:
            return exercise_web_inspector(left, right, base, visits)
        checked("wtype", "-k", "F12")
        wait("native developer tools frontend", ready)
        tool_id = tools_windows()[0]["id"]
        for shortcut in ["n", "t"]:
            key(shortcut)
            time.sleep(0.25)
            assert [w["id"] for w in tools_windows()] == [tool_id]
            assert ready()
        key("w")
        closed()
        left.focus()
        left.pixel(BLUE)
        key("i", shift=True)
        wait("reopened DevTools", ready)
        left.focus()
        key("i", shift=True)
        closed()
        left.focus()
        key("t", value="> developer tools")
        wait("tools from Finder", ready)
        left.focus()
        key("t", value=base + "/ridge")
        closed()
        left.title("Marble Ridge · Mellow Next")
        left.pixel(PLUM)
        right.title(EMPTY)
        assert visits == {"/lake": 1, "/ridge": 1}, visits
        key("1")
        left.pixel(BLUE)
        closed()
        checked("wtype", "-k", "F12")
        wait("last DevTools window", ready)
        left.focus()
        key("w")
        closed()
        left.title("Marble Ridge · Mellow Next")
        left.pixel(PLUM)
        right.title(EMPTY)
        print(
            "Chromium opened its local DevTools window from the keyboard and Finder. Hiding or closing the tab closed its tools. No peer loaded the site."
        )
        if mixed:
            key("t", value=base + "/lake?west")
            left.pixel(BLUE)
            choose_engine(True)
            left.pixel(GECKO)
            left.title("West shore · Mellow Next")

            def inspector():
                # The selected node in the bundled Firefox Inspector is blue.
                x = left.get()["rect"]["x"] + 246
                ppm = checked("grim", "-g", f"{x},437 185x245", "-t", "ppm", "-")
                return ppm.count(bytes.fromhex("0074e8")) > 500

            def web_page():
                x = left.get()["rect"]["x"] + 305
                return checked("grim", "-g", f"{x},550 1x1", "-t", "ppm", "-").endswith(
                    bytes.fromhex(GECKO)
                )

            wait("Gecko viewport", web_page)
            checked("wtype", "-s", "180", "-k", "F12")
            wait("embedded Gecko Inspector", inspector)
            assert not tools_windows()
            key("i", shift=True)
            wait("Gecko viewport restored", web_page)
            key("t", value="> developer tools")
            wait("Gecko Inspector from Finder", inspector)
            key("1")
            left.pixel(PLUM)
            key("2")
            left.pixel(GECKO)
            wait("no automatic toolbox on return", web_page)
            assert visits == {"/lake": 1, "/ridge": 1, "/lake?west": 2}, visits
            right.title(EMPTY)
            print(
                "Gecko opened the embedded Inspector for the active tab. Closing it restored the viewport. The Inspector stayed closed after a tab switch."
            )


def exercise_incoming(root, mixed):
    leave_page = Event()
    with (
        site(leave_page=leave_page) as (base, visits, requests),
        private_display(root, 2, WIDTH) as (start, db),
    ):

        def command(number):
            return [
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{number}",
                "--profile",
                db / f"peer-{number}.mellow.json",
            ]

        preview_title = "Preview · Mellow Next"
        first = start("peer-1", *command(1), "--preview", base + "/entry")
        wait("first window", lambda: len(windows(APP_ID)) == 1)
        second = start("peer-2", *command(2))
        wait("two windows", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)
        left.title(preview_title)
        left.pixel(BLUE)
        time.sleep(0.35)
        left.focus()
        check_private_page()
        checked("wtype", "-s", "100", "-k", "Return")
        left.pixel(GREEN)
        left.title(preview_title)
        assert not left.has_site_icon()
        right.focus()
        key("1")
        time.sleep(0.3)
        right.title(EMPTY)
        assert visits == {"/entry": 1, "/article": 1}, visits
        assert requests["cookie"] == 1, requests
        left.focus()
        checked("wtype", "-k", "Escape")
        left.title(EMPTY)
        key("t", shift=True)
        time.sleep(0.2)
        left.title(EMPTY)
        print(
            "The first link launches Preview. Links that open new windows stay in Preview. Dismissing it leaves nothing to reopen."
        )

        checked(*command(1), "--preview", base + "/form")
        left.title(preview_title)
        left.pixel(BLUE)
        checked("wtype", "-s", "180", "-k", "Return")
        left.pixel("da884a")
        time.sleep(0.25)
        key("Return")
        checked(
            "wtype",
            "-s",
            "90",
            "-k",
            "Return",
            "-s",
            "100",
            "-k",
            "Return",
            "-s",
            "200",
        )
        left.title(preview_title)
        left.pixel("da884a")
        assert visits["POST"] == 1 and not requests["/result"], (requests, visits)
        checked("wtype", "-k", "Escape")
        left.title(EMPTY)
        print("A form result cannot be kept or resubmitted as a new tab.")

        checked(*command(1), "--preview", base + "/lake?west")
        left.title(preview_title)
        left.pixel(BLUE)
        checked("wtype", "-s", "180", "-d", "20", DRAFT)
        left.pixel(GREEN)
        checked(*command(1), "--preview", base + "/finished")
        time.sleep(0.25)
        left.title(preview_title)
        left.pixel(GREEN)
        assert visits["/lake?west"] == 1 and not visits["/finished"], visits
        checked("wtype", "-s", "100", "-k", "Escape", "-s", "120", "-k", "Escape")
        time.sleep(0.25)
        left.title(preview_title)
        left.pixel(GREEN)
        assert visits["/lake?west"] == 1 and not visits["/finished"], visits
        checked("wtype", "-s", "100", "-k", "Escape", "-s", "120", "-k", "Return")
        left.title(preview_title)
        left.pixel("da884a")
        assert visits["/lake?west"] == 1 and visits["/finished"] == 1, visits
        checked("wtype", "-s", "100", "-k", "Escape")
        left.title(EMPTY)
        key("1")
        key("t", shift=True)
        time.sleep(0.2)
        left.title(EMPTY)
        right.focus()
        key("1")
        time.sleep(0.3)
        right.title(EMPTY)
        assert visits["/lake?west"] == 1 and visits["/finished"] == 1, visits
        assert len(windows(APP_ID)) == 2
        left.focus()
        print(
            "A second link waited while Preview had a draft. Cancelling kept the draft. Dismissing Preview opened the second link. Neither link synced."
        )

        key("n", value="Trails")
        if mixed:
            default_engine(True)
        key("t", value=base + "/lake")
        left.pixel(GECKO if mixed else BLUE)
        checked("wtype", "-s", "180", "-d", "20", DRAFT)
        left.pixel(GREEN)
        checked(*command(1), base + "/entry")
        left.title(preview_title)
        left.pixel(GECKO if mixed else BLUE)
        assert requests["cookie"] == 1, requests
        left.focus()
        key("l", value=base + "/article")
        left.pixel(GREEN)
        key("1")
        key("tab")
        left.title(preview_title)
        checked("wtype", "-s", "100", "-k", "Escape")
        left.title("Lake journal · Mellow Next")
        left.pixel(GREEN)
        assert visits["/lake"] == 1 and len(windows(APP_ID)) == 2, visits
        print(
            "A second launch hands the link to the open profile. Its original draft stays live. Two Previews use separate cookie stores."
        )

        checked(*command(1), "--preview", base + "/entry")
        left.title(preview_title)
        left.pixel(GECKO if mixed else BLUE)
        left.focus()
        checked("wtype", "-s", "180", "-k", "Return")
        left.pixel(GREEN)
        time.sleep(0.3)
        key("Return")
        checked(
            "wtype",
            "-s",
            "100",
            "-k",
            "Return",
            "-s",
            "100",
            "-k",
            "Down",
            "-s",
            "100",
            "-k",
            "Return",
        )
        left.title("Loose stone · Mellow Next")
        left.pixel(PLUM)
        time.sleep(0.35)
        assert visits["/entry"] == 3 and visits["/article"] == 4, visits
        assert requests["cookie"] == 3, requests
        right.focus()
        key("1")
        right.title("Loose stone · Mellow Next")
        right.pixel(PLUM)
        assert visits["/article"] == 5 and requests["cookie"] == 3, requests
        print(
            "Keep opens only the last address inside the chosen folder. Neither the new tab nor its peer receives the Preview cookie."
        )

        def choose_space(index):
            key("Return")
            steps = ["-k", "Down", "-s", "75"] * index
            checked("wtype", "-s", "100", *steps, "-k", "Return", "-s", "220")

        left.focus()
        key("t", value="> new isolated")
        checked(
            "wtype", "-s", "150", "-d", "10", "Workshop", "-s", "70", "-k", "Return"
        )
        isolated_title = "Workshop · Isolated Space · Mellow Next"
        left.title(isolated_title)
        key("n", value="Field reports")
        key("t", value="> back to spaces")
        left.title("Loose stone · Mellow Next")
        checked(*command(1), "--preview", base + "/entry")
        left.title(preview_title)
        left.pixel(GECKO if mixed else BLUE)
        checked("wtype", "-s", "180", "-k", "Return")
        left.pixel(GREEN)
        time.sleep(0.25)
        choose_space(1)
        checked("wtype", "-k", "Escape")
        left.title(preview_title)
        left.pixel(GREEN)
        assert visits["/article"] == 6 and requests["cookie"] == 4, requests
        choose_space(1)
        checked("wtype", "-k", "Down", "-s", "80", "-k", "Return")
        left.title(isolated_title)
        left.pixel(PLUM)
        right.focus()
        key("t", value="> isolated space 1")
        right.title(isolated_title)
        time.sleep(0.4)
        assert visits["/article"] == 7, visits
        key("1")
        right.pixel(PLUM)
        assert visits["/article"] == 8 and requests["cookie"] == 4, requests
        print(
            "Cancelling keeps Preview open. Only the chosen isolated folder receives the address. Neither device received the Preview cookie."
        )

        left.focus()
        checked(*command(1), "--preview", base + "/ridge")
        left.title(preview_title)
        left.pixel(PLUM)
        time.sleep(0.25)
        choose_space(1)
        checked("wtype", "-k", "Return")
        left.title("Marble Ridge · Mellow Next")
        right.focus()
        key("t", value="> back to spaces")
        right.title("Loose stone · Mellow Next")
        assert visits["/ridge"] == 2, visits
        print(
            "From an isolated Space, Keep can still send an incoming address to an ordinary Space."
        )

        left.focus()
        start_password_setup()
        type_password()
        type_password()
        child = protected_space(left)
        key("n", value="Summits")
        key("l", shift=True)
        wait("lock protected destination", no_protected_view)

        left.focus()
        checked(*command(1), "--preview", base + "/changing")
        left.title(preview_title)
        left.pixel(GECKO if mixed else BLUE)
        wait(
            "page waiting for password review",
            lambda: requests["/wait-for-review"] == 1,
        )
        time.sleep(0.25)
        choose_space(2)
        leave_page.set()
        wait("new Preview address", lambda: visits["/detour"] == 1)
        time.sleep(0.3)
        type_password()
        left.pixel(GREEN)
        time.sleep(0.3)
        left.title(preview_title)
        assert len(windows(APP_ID)) == 2
        checked("wtype", "-k", "Escape")
        left.title("Marble Ridge · Mellow Next")
        assert visits["/changing"] == visits["/detour"] == 1
        print(
            "A redirect during the password prompt cancels the handoff. Neither address is saved."
        )

        for keep in (False, True):
            left.focus()
            checked(*command(1), "--preview", base + "/entry")
            left.title(preview_title)
            left.pixel(GECKO if mixed else BLUE)
            checked("wtype", "-s", "180", "-k", "Return")
            left.pixel(GREEN)
            time.sleep(0.25)
            before = visits.copy()
            choose_space(2)
            if not keep:
                type_password("deliberately different test phrase")
                time.sleep(0.5)
                left.title(preview_title)
                assert len(windows(APP_ID)) == 2
                checked("wtype", "-k", "Escape")
                left.pixel(GREEN)
                assert visits == before
                choose_space(2)
            type_password()
            child = protected_space(left)
            child.title(PROTECTED_TITLE)
            assert visits == before, visits
            if keep:
                checked("wtype", "-k", "Down", "-s", "80", "-k", "Return")
                child.pixel(PLUM, x=420)
                assert visits["/article"] == before["/article"] + 1
            else:
                checked("wtype", "-k", "Escape")
                key("1")
                time.sleep(0.3)
                assert visits == before, visits
            key("l", shift=True)
            wait("lock after review", no_protected_view)
            left.title("Marble Ridge · Mellow Next")

        right.focus()
        before = visits.copy()
        key("t", value="> protected space 1")
        type_password()
        other = protected_space(right)
        time.sleep(0.35)
        assert visits == before, visits
        key("1")
        other.pixel(PLUM, x=420)
        assert visits["/article"] == before["/article"] + 1
        assert requests["cookie"] == 6, requests
        key("l", shift=True)
        wait("close protected peer", no_protected_view)
        print(
            "Unlocking and cancelling never create a tab. Keep opens a clean page in the protected folder. The peer loads it only after selection."
        )
        for window in (right, left):
            window.focus()
            key("q")
            if window is left:
                confirm_quit(window)
            wait("clean window close", lambda client=window: not client.get())


def zen_files(root, source, separate):
    snapshot = root / "zen-sessions.json"
    files = {}
    if separate:
        # A previous session can be older than the sidebar snapshot. Both
        # windows remember the same tabs, in addition to the current pins.
        old = {"windows": [source.copy(), source.copy()], "session": {"lastUpdate": 1798603200000}}
        files[root / "open tabs.json"] = json.dumps(old)
        source = dict(source, tabs=source["tabs"][:1], lastCollected=1798675200000)
        source.pop("splitViewData", None)
    files[snapshot] = json.dumps(source)
    for path, content in files.items():
        path.write_text(content)
    return files


def zen_frame(window, name):
    if folder := os.getenv("MELLOW_ZEN_SCREENS"):
        rect = window.get()["rect"]
        checked(
            "grim", "-g", f"{rect['x']},0 {WIDTH}x{rect['height']}",
            str(Path(folder) / f"{name}.png"),
        )


def exercise_zen(root, mixed, separate=False):
    with (
        site() as (base, visits, requests),
        private_display(root, 2, WIDTH) as (start, db),
    ):
        source = (ROOT / "crates/lab/src/trial/zen.json").read_text()
        files = zen_files(root, json.loads(source.replace("@ORIGIN@", base)), separate)
        session = None
        if separate:
            chooser, session = start_chooser(root, start)
            extra, snapshot = files

        def launch(i, review=False):
            # Add the second file interactively on the first device. Hand
            # both paths to the second device for its repeat review.
            selected = [snapshot] if separate and i == 1 else files
            return start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
                *(["--import-zen", *selected] if review else []),
                env=session,
            )

        first = launch(1, True)
        wait("import window", lambda: len(windows(APP_ID)) == 1)
        second = launch(2)
        wait("peer window", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)
        left.title(EMPTY)
        right.title(EMPTY)
        time.sleep(0.45)
        left.focus()
        if separate:
            # Keep this manual tile choice if the pair still offers both URLs.
            checked("wtype", "-s", "80", "-k", "space", "-s", "120")
            chosen = chooser / "Samples" / "Open tabs.json"
            # Cancellation, unreadable content, then a valid second file.
            # Each retry has to find the original review still open.
            for seq, data in enumerate((None, "invalid", files[extra]), 1):
                key("o")
                request = chooser / f"asked-{seq}"
                wait("session file picker", request.exists)
                assert request.read_text() == "one"
                if data is None:
                    (chooser / f"cancel-{seq}").touch()
                else:
                    chosen.write_text(data)
                (chooser / f"send-{seq}").touch()
                wait("session file reply", (chooser / f"answered-{seq}").exists)
                time.sleep(0.45)
                assert not requests, requests
            assert chosen.read_text() == files[extra]
        zen_frame(left, "pair" if separate else "snapshot")
        # Enter by itself and a browser shortcut must not accept the review
        # or reach the underlying page. Neither peer may load a site.
        checked("wtype", "-s", "75", "-k", "Return", "-s", "200")
        key("1")
        right.focus()
        key("1")
        time.sleep(0.25)
        assert not requests, requests
        left.focus()
        if not separate:
            checked("wtype", "-s", "80", "-k", "space", "-s", "120")
        key("Return")
        time.sleep(0.6)
        assert not requests, requests
        assert all(path.read_text() == data for path, data in files.items())
        left.title(EMPTY)
        right.title(EMPTY)
        right.focus()
        key("1")
        right.title("West shore · Mellow Next")
        right.pixel(BLUE)
        time.sleep(0.25)
        assert visits == {"/lake?west": 1}, visits
        left.focus()
        key("2")
        left.title("Lake journal · Mellow Next")
        left.pixel(BLUE, x=385)
        left.pixel(PLUM, x=785)
        assert visits == {"/lake?west": 1, "/lake": 1, "/ridge": 1}, visits
        if mixed:
            choose_engine(True)
            left.pixel(GECKO, x=385)
            left.pixel(PLUM, x=785)
            assert visits["/lake"] == 2, visits
        print(
            "A reviewed snapshot adds the selected pin and nested split without fetching either site. The peer loads only the tab it selects."
        )
        right.focus()
        key("q")
        second.wait(timeout=8)
        history = requests.copy()
        start("keyboard-restored", "wtype", "-k", "Escape", "-s", "3600000")
        time.sleep(0.25)
        restored = Window(launch(2, True))
        restored.focus()
        time.sleep(0.6)
        zen_frame(restored, "pair-repeat" if separate else "snapshot-repeat")
        key("Return")
        checked("wtype", "-s", "120", "-k", "Escape", "-s", "130")
        assert requests == history, (requests, history)
        key("1")
        restored.pixel(BLUE)
        assert visits["/lake?west"] == 2, visits
        assert all(path.read_text() == data for path, data in files.items())
        print(
            "Reviewing the same snapshot on the second device preserves the chosen URL and leaves the source untouched."
        )
        for window in (restored, left):
            window.focus()
            key("q")
            wait("clean window close", lambda client=window: not client.get())


def exercise_large(root, mixed):
    with (
        site() as (base, visits, requests),
        private_display(root, 2, WIDTH // 2, keyring=True) as (start, _),
    ):
        snapshot = root / "large.json"
        tabs = [
            {
                "zenSyncId": str(i),
                "zenWorkspace": "w",
                "entries": [{"url": base + "/ridge", "title": f"Trip {i}"}],
            }
            for i in range(10_000)
        ]
        tabs[-1]["entries"][0]["url"] = base + "/lake"
        data = {"spaces": [{"uuid": "w", "name": "Reading"}], "tabs": tabs}
        snapshot.write_text(json.dumps(data))
        client = start(
            "peer-1",
            BIN / "mellow-desktop",
            "--data",
            root / "db",
            "--import-zen",
            snapshot,
        )
        w = Window(client)
        w.title(EMPTY)
        w.focus()
        time.sleep(1.0)
        assert not requests, requests
        key("Return")
        time.sleep(1.0)
        assert not requests, requests
        key("9")
        w.title("Lake journal · Mellow Next")
        w.pixel(BLUE)
        wait("last tab visible", lambda: w.has_site_icon(510, 210))
        assert visits == {"/lake": 1}, visits
        key("1")
        w.title("Marble Ridge · Mellow Next")
        w.pixel(PLUM)
        wait("first tab visible", lambda: not w.has_site_icon(79, 641))
        key("9")
        w.pixel(BLUE)
        wait("last tab visible again", lambda: w.has_site_icon(510, 210))
        assert visits == {"/lake": 1, "/ridge": 1}, visits
        if mixed:
            choose_engine(True)
            w.pixel(GECKO)
            wait("last tab icon in Gecko", lambda: w.has_site_icon(510, 210))
            assert visits == {"/lake": 2, "/ridge": 1}, visits
        key("q")
        client.wait(timeout=12)
        print(
            "All 10,000 tabs stay idle until selected. Ctrl+9 reveals the last tab and Ctrl+1 returns to the first."
        )


def exercise_isolated(root, mixed):
    with (
        site() as (base, visits, requests),
        private_display(root, 2, WIDTH) as (start, db),
    ):

        def launch(i):
            return start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )

        first = launch(1)
        wait("first window", lambda: len(windows(APP_ID)) == 1)
        second = launch(2)
        wait("peer window", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)
        time.sleep(0.35)
        space = "Workshop · Isolated Space · Mellow Next"
        journal = "Lake journal · Mellow Next"

        def ordinary(peer):
            key("t", value="> back to spaces")
            peer.title(journal)
            assert len(windows(APP_ID)) == 2

        left.focus()
        key("t", value=base + "/lake")
        left.title(journal)
        left.pixel(BLUE)
        checked("wtype", "-s", "150", "-d", "20", DRAFT)
        left.pixel(GREEN)
        wait("ordinary icon", left.has_site_icon)
        key("t", value="> new isolated")
        checked(
            "wtype", "-s", "150", "-d", "10", "Workshop", "-s", "70", "-k", "Return"
        )
        left.title(space)
        assert not left.has_site_icon()
        key("1")
        key("t", value=base + "/entry")
        left.pixel(BLUE)
        if mixed:
            choose_engine(True)
            left.pixel(GECKO)
        assert not requests["cookie"]
        if not mixed:
            checked("wtype", "-s", "200", "-k", "F12")
            wait("isolated tools", lambda: len(tools_windows()) == 1)
            key("w")
            wait("isolated tools closed", lambda: not tools_windows())
            left.focus()
        ordinary(left)
        left.pixel(GREEN)
        assert left.has_site_icon()
        assert visits["/lake"] == 1, visits
        assert visits["/entry"] == (2 if mixed else 1), visits
        print(
            "Switching preserves a live draft. Isolated tabs have a separate sidebar and page storage."
        )

        right.focus()
        key("1")
        right.title(journal)
        right.pixel(BLUE)
        key("t", value="> isolated space 1")
        right.title(space)
        time.sleep(0.35)
        assert not right.has_site_icon()
        assert visits["/entry"] == (2 if mixed else 1), visits
        key("1")
        right.pixel(GECKO if mixed else BLUE)
        key("t", value=base + "/lake?west")
        right.pixel(BLUE)
        wait("isolated icon", right.has_site_icon)
        checked("wtype", "-s", "150", "-d", "18", DRAFT)
        right.pixel(GREEN)
        ordinary(right)

        left.focus()
        key("t", value="> workshop")
        left.title(space)
        left.pixel(GECKO if mixed else BLUE)
        assert not left.has_site_icon()
        assert visits["/lake?west"] == 1, visits
        key("2")
        left.pixel(BLUE)
        key("w")
        left.pixel(GECKO if mixed else BLUE)
        time.sleep(0.4)
        ordinary(left)
        left.pixel(GREEN)
        print(
            "The other device can enter the Space without a password. Only a local selection loads a page."
        )

        right.focus()
        key("t", value="> workshop")
        right.title(space)
        right.pixel(GREEN)
        key("l", shift=True)
        right.title(LOCK_TITLE)
        checked("wtype", "-s", "100", "-k", "Escape")
        right.title(space)
        right.pixel(GREEN)
        # The same document still accepts edits after Escape.
        checked("wtype", "-s", "75", "s")
        right.pixel("ffdddd")
        checked("wtype", "-s", "75", "-k", "BackSpace")
        right.pixel(GREEN)
        key("l", shift=True)
        right.title(LOCK_TITLE)
        checked("wtype", "-s", "100", "-k", "Right", "-s", "70", "-k", "Return")
        right.title(journal)
        right.pixel(BLUE)
        # The peer's ordinary draft is untouched, and no page loads again.
        left.pixel(GREEN)
        assert not requests["cookie"], requests
        assert visits == {"/lake": 2, "/entry": 3 if mixed else 2, "/lake?west": 2}, (
            visits
        )
        for path in [*db.rglob("*.sqlite*"), *root.glob("db-*/**/*.sqlite*")]:
            raw = path.read_bytes()
            for secret in [
                "Workshop",
                "An outside link",
                "West shore",
                "/entry",
                "/lake?west",
            ]:
                assert secret.encode() not in raw, path.name
        print(
            "A remote close while away preserves the editable draft inside its isolated Space."
        )
        print(
            "Locking a Space with a draft asks first. Escape keeps the draft. Confirming returns to the ordinary page."
        )

        def move(confirm, steps=1):
            key("t", value="> move to")
            for _ in range(steps):
                checked("wtype", "-s", "120", "-k", "Down")
            checked("wtype", "-s", "80", "-k", "Return")
            if confirm:
                checked("wtype", "-s", "120", "-k", "Down")
            checked("wtype", "-s", "110", "-k", "Return", "-s", "180")

        left.focus()
        move(False)
        left.title(journal)
        right.title(journal)
        left.pixel(GREEN)
        move(True)
        right.title(EMPTY)
        left.title(EMPTY)
        left.pixel(GREEN)
        checked("wtype", "-s", "100", "s")
        left.pixel("ffdddd")
        checked("wtype", "-s", "75", "-k", "BackSpace")
        left.pixel(GREEN)
        assert visits["/lake"] == 2, visits
        right.focus()
        key("t", value="> workshop")
        right.title(space)
        assert visits["/lake"] == 2, visits
        key("2")
        right.pixel(BLUE)
        time.sleep(0.35)
        assert visits["/lake"] == 3, visits
        move(True)
        key("l", shift=True)
        right.title(EMPTY)
        key("1")
        right.title(journal)
        right.pixel(BLUE)
        left.pixel(GREEN)
        assert visits["/lake"] == 4, visits
        print(
            "Moving an address in either direction requires confirmation. The original form stays editable in its own Space."
        )

        # Workshop already exists but was locked above. Open both
        # destinations in the same window and keep the peer in Home.
        right.focus()
        key("t", value="> workshop")
        right.title(space)
        ordinary(right)
        start_password_setup()
        type_password()
        type_password()
        protected_space(right)
        ordinary(right)
        before = visits.copy()
        move(False, 2)
        right.title(journal)
        move(True, 2)
        right.title(EMPTY)
        assert before == visits, visits
        key("Page_Down", shift=True)
        right.title(space)
        key("Page_Down", shift=True)
        protected_space(right)
        assert before == visits, visits
        key("1")
        right.pixel(BLUE)
        assert visits["/lake"] == before["/lake"] + 1, visits
        print("Moving to a protected Space loaded the page only after selection.")

        # A direct move between two separate stores must never pass through
        # the ordinary journal. A typed draft stays in the source renderer.
        checked("wtype", "-s", "150", "-d", "18", DRAFT)
        right.pixel(GREEN)
        move(False, 2)
        right.pixel(GREEN)
        move(True, 2)
        right.pixel(GREEN)
        checked("wtype", "-s", "90", "s")
        right.pixel("ffdddd")
        key("Page_Up", shift=True)
        right.title(space)
        assert visits["/lake"] == before["/lake"] + 1, visits
        key("2")
        right.pixel(BLUE)
        assert visits["/lake"] == before["/lake"] + 2, visits
        key("Page_Down", shift=True)
        protected_space(right)
        right.pixel("ffdddd")
        key("l", shift=True)
        # The protected title stays generic while the question is open.
        checked("wtype", "-s", "250", "-k", "Right", "-s", "70", "-k", "Return")
        right.title(EMPTY)
        left.pixel(GREEN)
        assert len(windows(APP_ID)) == 2
        print(
            "The isolated Space received the address in a new tab. The draft stayed in the protected Space."
        )


PROTECTED_TITLE = "Protected Space · Mellow Next"
SPACE_PASSWORD = "pines along the western ridge"


def start_password_setup():
    key("t", value="> new isolated")
    checked(
        "wtype",
        "-s",
        "150",
        "-d",
        "8",
        "Field notes",
        "-s",
        "110",
        "-k",
        "Down",
        "-k",
        "Return",
    )


def type_password(text=SPACE_PASSWORD):
    checked("wtype", "-s", "150", "-d", "5", text, "-s", "100", "-k", "Return")


def protected_space(peer):
    peer.title(PROTECTED_TITLE)
    assert peer.get()["focused"]
    assert len(windows(APP_ID)) == 2, "Unlocking should reuse the same browser window."
    time.sleep(0.3)
    return peer


def no_protected_view():
    return len(windows(APP_ID)) == 2 and all(
        w["name"] != PROTECTED_TITLE for w in windows(APP_ID)
    )


def exercise_zen_private(root, mixed, separate=False):
    with (
        site() as (base, visits, requests),
        private_display(root, 2, WIDTH) as (start, db),
    ):
        source = {
            "spaces": [
                {"uuid": "travel", "name": "Travel"},
                {"uuid": "folio", "name": "Field itinerary", "locked": True},
            ],
            "tabs": [
                {
                    "zenSyncId": "studio",
                    "zenWorkspace": "travel",
                    "userContextId": 4,
                    "entries": [{"url": base + "/ridge", "title": "Photo editors"}],
                },
                {
                    "zenSyncId": "journey",
                    "zenWorkspace": "folio",
                    "entries": [{"url": base + "/lake", "title": "East lookout"}],
                },
            ],
        }
        files = zen_files(root, source, separate)

        def launch(i):
            return start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
                "--import-zen",
                *reversed(files),
            )

        first = launch(1)
        wait("import window", lambda: len(windows(APP_ID)) == 1)
        second = launch(2)
        wait("peer window", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)
        time.sleep(0.5)
        left.focus()
        key("p")
        checked("wtype", "-s", "120", "-k", "Return")
        type_password()
        type_password()
        child = protected_space(left)
        checked("wtype", "-k", "Down", "-s", "100", "-k", "Return", "-s", "175")
        key("Return")
        time.sleep(0.45)
        assert not requests, requests
        key("1")
        child.pixel(BLUE, x=420)
        if mixed:
            choose_engine(True)
            child.pixel(GECKO, x=420)
        child.title(PROTECTED_TITLE)
        key("l", shift=True)
        wait("Space lock", no_protected_view)
        before = requests.copy()
        key("1")
        left.title(EMPTY)
        assert not visits["/ridge"], visits
        assert all(path.read_text() == data for path, data in files.items())
        print(
            "The locked Zen Space opens only in the new protected Space. The container is not imported."
        )

        right.focus()
        key("p")
        checked("wtype", "-s", "175", "-k", "Return")
        type_password()
        child = protected_space(right)
        # Reusing the existing destination still requires source selection
        # and a separate confirmation. Enter alone must leave the review up.
        checked("wtype", "-k", "Return", "-s", "150", "-k", "Return", "-s", "150")
        key("2")
        time.sleep(0.15)
        assert requests == before, requests
        key("Return")
        time.sleep(0.6)
        assert requests == before, requests
        key("2")
        child.pixel(PLUM, x=420)
        key("1")
        child.pixel(GECKO if mixed else BLUE, x=420)
        child.title(PROTECTED_TITLE)
        key("l", shift=True)
        wait("Space lock", no_protected_view)
        before = requests.copy()
        for peer in left, right:
            peer.focus()
            key("1")
            key("t", shift=True)
            time.sleep(0.2)
            peer.title(EMPTY)
        assert requests == before, requests
        assert visits["/ridge"] == 1, visits
        assert all(path.read_text() == data for path, data in files.items())
        for path in [*db.rglob("*.sqlite*"), *root.glob("db-*/**/*.sqlite*")]:
            raw = path.read_bytes()
            for secret in [
                SPACE_PASSWORD,
                "Field itinerary",
                "East lookout",
                "Photo editors",
                "/ridge",
                "/lake",
            ]:
                assert secret.encode() not in raw, path.name
        print(
            "A second device can add one container after unlocking. Neither ordinary sidebar can reopen these pages."
        )


def exercise_zen_pins(root):
    with (
        site() as (base, visits, requests),
        headless_display(root, WIDTH, keyring=True) as start,
    ):
        def pin(name, original, current):
            return {
                "zenSyncId": name, "zenWorkspace": "alps", "pinned": True,
                "_zenPinnedInitialState": {"entry": {"url": base + original}},
                "entries": [{"url": base + current}],
            }

        source = {
            "spaces": [{"uuid": "alps", "name": "Travel journal"}],
            "tabs": [
                dict(pin("tile", "/ridge", "/lake?tile"), zenEssential=True),
                pin("one", "/ridge?one", "/lake"),
                pin("two", "/ridge?two", "/lake?west"),
            ],
        }
        files = zen_files(root, source, False)
        start("keyboard", "wtype", "-k", "Escape", "-s", "3600000")
        time.sleep(0.25)
        client = start(
            "peer-1", BIN / "mellow-desktop", "--data", root / "data",
            "--import-zen", *files,
        )
        window = Window(client)
        window.focus()
        time.sleep(0.5)
        for _ in range(3):
            key("a")
        time.sleep(0.2)
        zen_frame(window, "current-pins")
        key("Return")
        time.sleep(0.4)
        assert not requests, requests
        for index, (path, shade) in enumerate(
            [("/ridge", PLUM), ("/lake", BLUE), ("/lake?west", BLUE)], 1
        ):
            key(str(index))
            window.pixel(shade)
            wait("address choice", lambda path=path: visits.get(path) == 1)
        assert visits == {"/ridge": 1, "/lake": 1, "/lake?west": 1}, visits
        key("q")
        assert client.wait(timeout=12) == 0
        print("Both pins used their current addresses. The Essential kept its original address.")


def exercise_zen_pair(root, mixed):
    trial = root / "pin-choices"
    trial.mkdir(mode=0o700)
    exercise_zen_pins(trial)
    for run in (exercise_zen, exercise_zen_private):
        trial = root / run.__name__
        trial.mkdir(mode=0o700)
        run(trial, mixed, separate=True)


def exercise_session_lock(root, mixed):
    from session_lock_test import login, private_login_bus

    with site() as (base, visits, _), private_display(root, 2, WIDTH) as (start, db):
        environment = private_login_bus(root, start)

        def launch(i):
            return start(
                f"peer-{i}", BIN / "mellow-desktop", "--data", root / f"db-{i}",
                "--profile", db / f"peer-{i}.mellow.json", env=environment,
            )

        with login(root) as session:
            first = launch(1)
            wait("first window", lambda: len(windows(APP_ID)) == 1)
            second = launch(2)
            wait("peer window", lambda: len(windows(APP_ID)) == 2)
            left = Window(first)
            left.focus()
            key("t", value=base + "/lake")
            left.title("Lake journal · Mellow Next")
            left.pixel(BLUE)
            assert session.resolved.wait(3)
            binary = helper_binary(mixed)
            earlier = renderer_children(first, binary)

            def locked():
                left.title("Lake journal · Mellow Next")
                left.pixel(BLUE)
                assert left.get()["focused"]
                wait(
                    "protected process exit",
                    lambda: renderer_children(first, binary) == earlier,
                )
                assert visits["/lake"] == 1, visits

            def unlock():
                key("t", value="> protected space 1")
                type_password()
                protected_space(left)
                key("1")
                left.pixel(PLUM, x=420)

            start_password_setup()
            type_password()
            type_password()
            protected_space(left)
            key("t", value=base + "/ridge")
            left.pixel(PLUM, x=420)
            if mixed:
                choose_engine(True)
                wait("Gecko opened the page", lambda: visits["/ridge"] == 2)
                left.pixel(PLUM, x=420)
            session.lock("/org/freedesktop/login1/session/c99")
            session.changed("Active", True)
            session.changed("LockedHint", False)
            session.changed("IdleHint", True)
            time.sleep(0.35)
            left.title(PROTECTED_TITLE)
            left.pixel(PLUM, x=420)
            # Keep the button down across a real display change. A GPUI
            # drag preview can outlive the Space which supplied its title.
            pointer = start(
                "pointer", ROOT / "target/debug/examples/smoke-pointer", root, stdin=sp.PIPE
            )
            wait("pointer seat", has_pointer)
            bounds = left.get()["rect"]

            def send(command):
                pointer.stdin.write((command + "\n").encode())
                pointer.stdin.flush()
                time.sleep(0.055)

            def move(x, y):
                send(f"move {bounds['x'] + x} {y} {2 * WIDTH} {bounds['height']}")

            def strip():
                geometry = f"{bounds['x'] + 429},309 125x22"
                return checked("grim", "-g", geometry, "-t", "ppm", "-").split(b"\n", 3)[-1]

            before = strip()
            move(77, 139)
            send("press")
            try:
                for step in range(1, 8):
                    move(77 + step * 49, 139 + step * 26)
                wait("floating tab label", lambda: strip() != before)
                (pid,) = renderer_children(first, binary) - earlier
                with suspended(first, binary, pid):
                    session.lock()
                    locked()
                    left.pixel(BLUE, x=503, y=320)
            finally:
                send("release")
            print("Locking removed the dragged tab title while its renderer was stalled.")

            unlock()
            session.changed("LockedHint", True)
            locked()
            unlock()
            session.changed("Active", False)
            locked()
            unlock()
            key("Page_Up", shift=True)
            left.title("Lake journal · Mellow Next")
            assert renderer_children(first, binary) - earlier
            session.sleep(True)
            locked()
            key("Page_Down", shift=True)
            time.sleep(0.25)
            locked()
            print("System sleep also closed a protected Space in the background.")

            unlock()
            session.sleep(False)
            locked()
            unlock()
            session.changed("LockedHint", None)
            locked()
            unlock()
        locked()
        print("The window stayed focused through lock, wake and login manager exit.")
        with login(root, display=True) as session:
            assert session.resolved.wait(8)
            unlock()
            session.lock()
            locked()
            print("After the login manager restarted, the browser found the display session.")

            # An ordinary New tab that waits for the journal must not delay
            # the lock of a protected Space parked in the same window.
            (journal,) = (root / "db-1").glob("*.sqlite")
            right = Window(second)

            def parked_closes(leave):
                unlock()
                key("Page_Up", shift=True)
                left.title("Lake journal · Mellow Next")
                assert renderer_children(first, binary) - earlier
                saved = journal_ops(journal, own=True)
                with busy_journal(journal):
                    deadline = time.monotonic() + HELD_LIMIT
                    key("t", value=base + "/ridge")
                    time.sleep(0.3)
                    assert journal_ops(journal, own=True) == saved
                    left.title("Lake journal · Mellow Next")
                    leave()
                    while renderer_children(first, binary) != earlier:
                        assert time.monotonic() < deadline, (
                            "A background protected page outlived the lock "
                            "while New tab was saving."
                        )
                        time.sleep(0.05)
                    # The lock must not have dropped or committed the edit.
                    assert journal_ops(journal, own=True) == saved
                left.focus()
                left.title("Marble Ridge · Mellow Next")
                assert renderer_children(first, binary) == earlier
                # The locked Space is gone from the cycle, even after the
                # ordinary save completes and the window gets focus back.
                key("Page_Down", shift=True)
                time.sleep(0.25)
                left.title("Marble Ridge · Mellow Next")
                assert renderer_children(first, binary) == earlier
                key("w")
                left.title("Lake journal · Mellow Next")

            parked_closes(session.lock)
            parked_closes(right.focus)
            print("A waiting New tab did not keep a background protected Space open.")


def exercise_protected(root, mixed):
    with (
        site() as (base, visits, requests),
        private_display(root, 2, WIDTH) as (start, db),
    ):

        def launch(i):
            return start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )

        first = launch(1)
        wait("first window", lambda: len(windows(APP_ID)) == 1)
        second = launch(2)
        wait("peer window", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)
        time.sleep(0.35)

        def unlock(peer, wrong_first=False):
            peer.focus()
            key("t", value="> protected space 1")
            if wrong_first:
                type_password("another phrase for the wrong device")
                time.sleep(0.5)
                assert len(windows(APP_ID)) == 2
            type_password()
            return protected_space(peer)

        def locked():
            wait("two ordinary windows", no_protected_view)
            assert all(w["name"] != PROTECTED_TITLE for w in windows(APP_ID))

        left.focus()
        start_password_setup()
        type_password()
        type_password("different password for confirmation")
        time.sleep(0.35)
        locked()
        type_password()
        type_password()
        child = protected_space(left)
        assert not requests, requests
        key("t", value=base + "/entry")
        child.pixel(BLUE, x=420)
        check_private_page()
        if mixed:
            choose_engine(True)
            child.pixel(GECKO, x=420)
        child.title(PROTECTED_TITLE)
        right.title(EMPTY)
        assert not requests["cookie"]
        before = visits.copy()
        key("Page_Up", shift=True)
        left.title(EMPTY)
        key("Page_Down", shift=True)
        left.title(PROTECTED_TITLE)
        left.pixel(GECKO if mixed else BLUE, x=420)
        assert before == visits
        print("Switching Spaces kept the protected page in its original window.")
        key("t", value=base + "/article")
        child.pixel(GREEN, x=420)
        if mixed:
            choose_engine(True)
            wait(
                "Gecko uses the same protected profile", lambda: requests["cookie"] == 2
            )
            time.sleep(0.35)
            child.pixel(GREEN, x=420)
        assert requests["cookie"] == (2 if mixed else 1)
        key("w")
        print("Two protected tabs shared a cookie and local storage in each engine.")
        key("l", shift=True)
        locked()
        before = requests.copy()
        right.focus()
        key("1")
        key("t", shift=True)
        time.sleep(0.35)
        right.title(EMPTY)
        assert requests == before, requests
        print(
            "Creating a Space requires the same password twice. The protected window title stays generic, and the ordinary sidebar cannot reopen the page."
        )

        child = unlock(right, wrong_first=True)
        time.sleep(0.3)
        assert requests == before, requests
        key("1")
        child.pixel(GECKO if mixed else BLUE, x=420)
        key("t", value=base + "/ridge")
        child.pixel(PLUM, x=420)
        child.title(PROTECTED_TITLE)
        left.focus()
        locked()
        assert visits["/ridge"] == 1
        key("t", value=base + "/lake")
        left.title("Lake journal · Mellow Next")
        left.pixel(BLUE)
        time.sleep(0.3)
        print(
            "Wrong passwords leave the Space locked. Unlocking alone makes no page requests. Focus loss locks the protected Space."
        )

        binary = helper_binary(mixed)
        earlier = renderer_children(first, binary)
        child = unlock(left)
        assert visits["/ridge"] == 1
        key("2")
        child.pixel(PLUM, x=420)
        key("1")
        child.pixel(GECKO if mixed else BLUE, x=420)
        child.title(PROTECTED_TITLE)
        assert requests["cookie"] == before["cookie"], requests

        key("t", value=base + "/lookout")
        child.pixel("f01e72", x=420, tolerance=7)
        if mixed:
            choose_engine(True)
            wait("Gecko video", lambda: visits["/lookout"] == 2)
        child.pixel("12d4e5", x=420, tolerance=7)
        child.pixel("f01e72", x=420, tolerance=7)
        (pid,) = renderer_children(first, binary) - earlier
        # The renderer cannot help with the lock or answer a close request.
        # Its last movie frame must disappear just the same.
        with suspended(first, binary, pid):
            key("l", shift=True)
            locked()
            left.title("Lake journal · Mellow Next")
            left.pixel(BLUE)
            wait(
                "protected renderer retired",
                lambda: pid not in renderer_children(first, binary),
            )
        print("Lock hides live video and stops the suspended helper.")
        assert visits["/lookout"] == (2 if mixed else 1)

        # A question about a draft must not hold up a lock on focus loss.
        def shade():
            origin = left.get()["rect"]["x"]
            return checked("grim", "-g", f"{origin + 420},140 1x1", "-t", "ppm", "-")[-3:]

        def ask():
            key("l", shift=True)
            # The protected title stays generic, so look for the dimmed page.
            wait("lock question", lambda: sum(shade()) < sum(bytes.fromhex(GREEN)) - 60)
            left.title(PROTECTED_TITLE)

        unlock(left)
        key("t", value=base + "/lake?west")
        left.pixel(BLUE, x=420)
        if mixed:
            choose_engine(True)
            wait("Gecko draft", lambda: visits["/lake?west"] == 2)
            left.pixel(BLUE, x=420)
        checked("wtype", "-s", "150", "-d", "18", DRAFT)
        left.pixel(GREEN, x=420)
        ask()
        checked("wtype", "-s", "100", "-k", "Escape")
        left.pixel(GREEN, x=420)
        ask()
        # Choose Lock Space, but leave before confirming it.
        checked("wtype", "-s", "100", "-k", "Right", "-s", "100")
        left.title(PROTECTED_TITLE)
        held = renderer_children(first, binary) - earlier
        assert held
        right.focus()
        wait_for(no_protected_view, seconds=3)
        wait("draft renderer retired", lambda: not held & renderer_children(first, binary))
        right.title(EMPTY)
        left.title("Lake journal · Mellow Next")
        left.focus()
        time.sleep(0.3)
        left.title("Lake journal · Mellow Next")
        left.pixel(BLUE)
        # Return now belongs to the ordinary page. An old question would take it.
        checked("wtype", "-s", "100", "-k", "Return")
        left.pixel("ffdddd")
        left.title("Lake journal · Mellow Next")
        assert len(windows(APP_ID)) == 2
        assert visits["/lake?west"] == (2 if mixed else 1), visits
        print(
            "Focus loss locks a Space while the lock question is open. "
            "Return then reaches only the ordinary page."
        )
        right.focus()
        key("1")
        right.title("Lake journal · Mellow Next")
        right.pixel(BLUE)
        assert visits["/ridge"] == 2
        assert visits["/lake"] == 2
        assert visits["/entry"] == (4 if mixed else 3), visits
        for path in [*db.rglob("*.sqlite*"), *root.glob("db-*/**/*.sqlite*")]:
            raw = path.read_bytes()
            for secret in [
                SPACE_PASSWORD,
                "Field notes",
                "An outside link",
                "Marble Ridge",
                "/lookout",
                "/entry",
                "/ridge",
                "/lake?west",
                "West shore",
                DRAFT,
            ]:
                assert secret.encode() not in raw, path.name
        print(
            "The encrypted stream catches up while locked. Temporary site data clears cookies on lock. Ordinary tabs still sync independently."
        )


def exercise_new_tab_space(root, mixed):
    with (
        site() as (base, visits, _),
        private_display(root, 2, WIDTH) as (start, db),
    ):

        def launch(i):
            return start(
                f"peer-{i}",
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )

        first = launch(1)
        wait("first browser", lambda: len(windows(APP_ID)) == 1)
        second = launch(2)
        wait("peer", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)
        time.sleep(0.35)
        left.focus()
        if mixed:
            default_engine(True)
        color = GECKO if mixed else BLUE

        # Create ordinary Space Work with Lake journal (and a live local draft),
        # and place Marble Ridge in Home so each Space has distinct contents.
        key("n", shift=True, value="Work")
        left.title(EMPTY)
        key("t", value=base + "/lake")
        left.title("Lake journal · Mellow Next")
        left.pixel(color)
        wait("journal in Work row 1", lambda: left.has_site_icon(126, 26))
        checked("wtype", "-s", "180", "-d", "20", DRAFT)
        left.pixel(GREEN)

        key("Page_Up", shift=True)
        left.title(EMPTY)
        key("t", value=base + "/ridge")
        left.title("Marble Ridge · Mellow Next")
        left.pixel(PLUM)

        key("Page_Down", shift=True)
        left.title("Lake journal · Mellow Next")
        left.pixel(GREEN)

        # Confirm peer sees Ridge in Home and Lake journal in Work.
        right.focus()
        key("1")
        right.title("Marble Ridge · Mellow Next")
        right.pixel(PLUM)
        key("Page_Down", shift=True)
        right.title(EMPTY)
        key("1")
        right.title("Lake journal · Mellow Next")
        right.pixel(color)
        wait("journal in Work on peer", lambda: right.has_site_icon(126, 26))

        # Open New Tab in Work on left and type a URL without submitting.
        left.focus()
        key("t")
        checked("wtype", "-s", "90", "-d", "6", base + "/finished", "-s", "80")
        assert visits["/finished"] == 0, visits

        # Peer moves the underlying active tab (Lake journal) from Work to Home.
        right.focus()
        left_x = left.get()["rect"]["x"]

        def left_sidebar_icons():
            return checked(
                "grim", "-g", f"{left_x + 8},126 44x62", "-t", "ppm", "-"
            )

        before = left_sidebar_icons()
        key("t", value="> move to")
        checked("wtype", "-s", "100", "-k", "Return", "-s", "120")
        wait("journal moved to Home on peer", lambda: right.has_site_icon(162, 26))
        right.title("Lake journal · Mellow Next")
        right.pixel(color)
        wait("remote move reached left", lambda: left_sidebar_icons() != before)
        assert visits["/finished"] == 0, visits

        # Submitting Enter must create /finished in original Space Work and show it.
        left.focus()
        checked("wtype", "-s", "80", "-k", "Return")
        left.title("Trail guide · Mellow Next")
        left.pixel("da884a")
        wait("Work has no journal icon", lambda: not left.has_site_icon())
        assert visits == {"/lake": 2, "/ridge": 2, "/finished": 1}, visits

        # Prove Home still holds Ridge (1) and the intact Lake journal draft (2),
        # while Work holds Trail guide (1).
        key("Page_Up", shift=True)
        key("1")
        left.title("Marble Ridge · Mellow Next")
        left.pixel(PLUM)
        key("2")
        left.title("Lake journal · Mellow Next")
        left.pixel(GREEN)
        wait("journal in Home row 2", lambda: left.has_site_icon(162, 26))
        key("Page_Down", shift=True)
        left.title("Trail guide · Mellow Next")
        left.pixel("da884a")
        wait("Work still has no journal icon", lambda: not left.has_site_icon())

        # Peer also confirms Home has Ridge + Lake journal and Work has Trail guide.
        right.focus()
        right.title("Lake journal · Mellow Next")
        right.pixel(color)
        wait("peer journal still in Home", lambda: right.has_site_icon(162, 26))
        key("1")
        right.title("Marble Ridge · Mellow Next")
        right.pixel(PLUM)
        key("Page_Down", shift=True)
        right.title(EMPTY)
        key("1")
        right.title("Trail guide · Mellow Next")
        right.pixel("da884a")
        assert visits == {"/lake": 2, "/ridge": 2, "/finished": 2}, visits
        print(
            "The new tab opened in the original Space. The tab that moved kept its draft in Personal."
        )


def exercise_engine_inheritance(root, _mixed):
    """Follow one tab through the global, Space and tab engine choices."""
    lake, west = "Lake journal · Mellow Next", "West shore · Mellow Next"
    # The fixture paints the journal by User-Agent. BLUE is Chromium.
    with (
        site() as (base, visits, _),
        private_display(root, 2, WIDTH) as (start, db),
    ):

        def launch(i, name):
            return start(
                name,
                BIN / "mellow-desktop",
                "--data",
                root / f"db-{i}",
                "--profile",
                db / f"peer-{i}.mellow.json",
            )

        def panes(window, first, second):
            window.pixel(first, x=375)
            window.pixel(second, x=775)

        def settled(journal, shore):
            time.sleep(0.4)
            assert visits == {"/lake": journal, "/lake?west": shore}, visits

        def choose(index):
            checked(
                "wtype", "-s", "100", *(["-k", "Down", "-s", "75"] * index),
                "-k", "Return", "-s", "400",
            )

        first = launch(1, "peer-1")
        wait("first browser", lambda: len(windows(APP_ID)) == 1)
        second = launch(2, "peer-2")
        wait("peer", lambda: len(windows(APP_ID)) == 2)
        left, right = Window(first), Window(second)
        time.sleep(0.35)
        left.focus()
        default_engine(False)
        key("n", shift=True, value="Development")
        left.title(EMPTY)
        # Space settings, "Default engine", then Gecko.
        key("t", value="> space settings")
        choose(2)
        choose(2)
        key("t", value=base + "/lake")
        left.title(lake)
        left.pixel(GECKO)
        key("t", value=base + "/lake?west")
        left.title(west)
        left.pixel(GECKO)
        settled(1, 1)
        choose_engine(False)
        left.pixel(BLUE)
        settled(1, 2)
        key("1")
        left.title(lake)
        key("s", shift=True, value="west")
        panes(left, GECKO, BLUE)
        settled(1, 2)

        right.focus()
        key("Page_Down", shift=True)
        key("1")
        right.title(lake)
        panes(right, GECKO, BLUE)
        key("2")
        right.title(west)
        settled(2, 3)
        print(
            "Chromium is the global default and Gecko the Space default. One tab with a Chromium override sat beside its Gecko neighbor in both windows."
        )

        # Each choice restarts only the tab it names. The peer's copy of
        # that tab stays loaded, so its row was never replaced.
        left.focus()
        key("2")
        left.title(west)
        choose_engine(True)
        panes(left, GECKO, GECKO)
        settled(2, 4)
        choose_engine(False)
        panes(left, GECKO, BLUE)
        settled(2, 5)
        key("e")
        choose(0)
        panes(left, GECKO, GECKO)
        settled(2, 6)
        panes(right, GECKO, BLUE)
        assert right.get()["name"] == west
        right.focus()
        key("r")
        panes(right, GECKO, GECKO)
        settled(2, 7)
        print(
            "Only the selected pane reloaded. Clearing the override restored Gecko, including on the peer’s next reload."
        )

        # Personal has no default. The first entry in "Move to…" is Personal.
        left.focus()
        key("t", value="> move to")
        choose(0)
        left.title(west)
        panes(left, GECKO, GECKO)
        settled(2, 7)
        key("r")
        panes(left, BLUE, BLUE)
        settled(2, 8)
        key("Page_Down", shift=True)
        key("1")
        left.title(lake)
        panes(left, GECKO, GECKO)
        key("Page_Up", shift=True)
        key("1")
        left.title(west)
        right.focus()
        if right.get()["name"] != west:
            key("Page_Up", shift=True)
            key("1")
        right.title(west)
        panes(right, GECKO, GECKO)
        settled(2, 8)
        key("r")
        panes(right, BLUE, BLUE)
        settled(2, 9)
        print(
            "The moved tab stayed loaded in both windows. It used the global default, Chromium, on reload. The other tab kept Gecko."
        )

        left.focus()
        key("q")
        assert first.wait(timeout=12) == 0
        # Seed Sway's virtual keyboard again for the new Wayland connection.
        start("keyboard-restored", "wtype", "-k", "Escape", "-s", "3600000")
        time.sleep(0.25)
        left = Window(launch(1, "peer-restored"))
        time.sleep(0.35)
        left.focus()
        settled(2, 9)
        key("1")
        wait("restored tab", lambda: left.get()["name"] in (lake, west))
        if left.get()["name"] == west:
            panes(left, BLUE, BLUE)
            key("Page_Down", shift=True)
            key("1")
            left.title(lake)
            panes(left, GECKO, GECKO)
            key("Page_Up", shift=True)
        else:
            panes(left, GECKO, GECKO)
            key("Page_Up", shift=True)
            key("1")
            left.title(west)
            panes(left, BLUE, BLUE)
        left.title(west)
        settled(3, 10)

        # Chromium is also the platform default. A Gecko default from the
        # peer shows that the restored tab follows the global choice.
        right.focus()
        default_engine(True)
        panes(right, BLUE, BLUE)
        left.focus()
        panes(left, BLUE, BLUE)
        settled(3, 10)
        key("r")
        panes(left, GECKO, GECKO)
        key("Page_Down", shift=True)
        left.title(lake)
        key("r")
        panes(left, GECKO, GECKO)
        settled(4, 11)
        print(
            "After a restart, each tab opened once in its inherited engine. The moved tab then followed a new global default."
        )


def interrupt(signum, _frame):
    raise SystemExit(128 + signum)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument(
        "--mixed", action="store_true", help="exercise live Chromium and Gecko panes"
    )
    cli.add_argument(
        "--webkit", action="store_true", help="use WebKit for this check"
    )
    mode = cli.add_mutually_exclusive_group()
    mode.add_argument(
        "--engine-checks", action="store_true", help="cancel and repeat the local engine checks"
    )
    mode.add_argument(
        "--quit", action="store_true", help="check unsaved edits on window close"
    )
    mode.add_argument(
        "--link", action="store_true", help="link personal devices on a private relay"
    )
    mode.add_argument(
        "--change-server", action="store_true", help="review two direct server key changes"
    )
    mode.add_argument(
        "--links", action="store_true", help="open page links in two live windows"
    )
    mode.add_argument(
        "--ubo-picker", action="store_true", help="hide an element with the uBlock Origin picker in a Gecko split pane"
    )
    mode.add_argument(
        "--organize", action="store_true", help="drag tabs in two live windows"
    )
    mode.add_argument(
        "--sidebar-timing", action="store_true", help="time replies from visible sidebars"
    )
    mode.add_argument(
        "--offline",
        action="store_true",
        help="recover a navigation after an offline conflict",
    )
    mode.add_argument(
        "--form-redirect",
        action="store_true",
        help="check that a redirected form result stays on the submitting device",
    )
    mode.add_argument(
        "--history",
        action="store_true",
        help="keep drafts through page history changes",
    )
    mode.add_argument(
        "--cached-draft",
        action="store_true",
        help="check that a draft restored by Back stays in Recovered after another device closes the tab",
    )
    mode.add_argument(
        "--finder-reorder",
        action="store_true",
        help="check Enter in Finder after a peer renames or closes the highlighted tab",
    )
    mode.add_argument(
        "--search-history",
        action="store_true",
        help="find a closed tab in Search history and Finder, then clear the history",
    )
    mode.add_argument(
        "--ladybird-preview",
        action="store_true",
        help="try a Chromium tab in the disposable Ladybird view on Linux",
    )
    mode.add_argument(
        "--cleanup", action="store_true", help="verify cleanup after a crash"
    )
    mode.add_argument(
        "--reader", action="store_true", help="check the platform accessibility tree"
    )
    mode.add_argument(
        "--preedit", action="store_true", help="check text composition on a private Wayland display"
    )
    mode.add_argument(
        "--login",
        action="store_true",
        help="check sign-in focus during a remote navigation",
    )
    mode.add_argument(
        "--capture",
        action="store_true",
        help="exercise one-time camera and microphone permission using synthetic devices in bubblewrap",
    )
    mode.add_argument(
        "--stall", action="store_true", help="suspend a page helper on Linux"
    )
    mode.add_argument(
        "--packaged-ubo", action="store_true", help="check the optional Linux uBlock Origin launcher"
    )
    mode.add_argument(
        "--storage", action="store_true", help="check site data across Spaces"
    )
    mode.add_argument(
        "--profile-rollback", action="store_true", help="refuse a newer profile, then switch engines"
    )
    mode.add_argument(
        "--device-sites", action="store_true", help="check default site data in a new desktop profile"
    )
    mode.add_argument(
        "--persistent",
        action="store_true",
        help="verify saved sign-ins after a full quit",
    )
    mode.add_argument(
        "--uploads", action="store_true", help="exercise reviewed file selection"
    )
    mode.add_argument(
        "--switcher", action="store_true", help="exercise keyboard tab switching"
    )
    mode.add_argument("--dialogs", action="store_true", help="exercise website prompts")
    mode.add_argument(
        "--address-close",
        action="store_true",
        help="check the address field after a peer closes that split pane",
    )
    mode.add_argument("--downloads", action="store_true", help="confirm file downloads")
    mode.add_argument("--tools", action="store_true", help="exercise developer tools")
    mode.add_argument(
        "--isolated", action="store_true", help="exercise isolated Spaces"
    )
    mode.add_argument(
        "--linked", action="store_true", help="test linked input in two local engines"
    )
    mode.add_argument(
        "--linked-history", action="store_true", help="test local comparison history during a slow load"
    )
    mode.add_argument(
        "--retry-pane",
        choices=("Chromium", "Gecko"),
        help="retry one failed comparison pane",
    )
    mode.add_argument(
        "--three-engines",
        action="store_true",
        help="compare Chromium, Gecko and WebKit",
    )
    cli.add_argument(
        "--ladybird", action="store_true", help="use Ladybird in the offline lab"
    )
    mode.add_argument(
        "--four-engines",
        action="store_true",
        help="include Ladybird in the offline comparison",
    )
    mode.add_argument(
        "--groups",
        action="store_true",
        help="select multiple tabs and split panes by dragging",
    )
    mode.add_argument(
        "--fullscreen",
        action="store_true",
        help="check full-screen video inside a split",
    )
    mode.add_argument(
        "--session-lock", action="store_true", help="simulate Linux session lock and sleep"
    )
    mode.add_argument(
        "--protected", action="store_true", help="exercise password-protected Spaces"
    )
    mode.add_argument(
        "--large", action="store_true", help="navigate 10,000 imported tabs"
    )
    mode.add_argument("--zen-pair", action="store_true", help="review a Zen snapshot with a session file")
    mode.add_argument("--zen", action="store_true", help="exercise one-way Zen import")
    mode.add_argument(
        "--zen-private",
        action="store_true",
        help="review a locked Space and a container in a protected Space",
    )
    mode.add_argument(
        "--incoming", action="store_true", help="exercise disposable incoming links"
    )
    mode.add_argument(
        "--engine-inheritance",
        action="store_true",
        help="follow a tab through global, Space and tab engine choices, a move and a restart",
    )
    mode.add_argument(
        "--new-tab-space",
        action="store_true",
        help="check that a new tab stays in its original Space after a peer moves the tab you were viewing",
    )
    cli.add_argument(
        "--undo-on-peer",
        action="store_true",
        help="reopen the closed selection in the second window",
    )
    cli.add_argument(
        "--stale-move",
        action="store_true",
        help="check that an open Move to menu cannot break a new split from another device",
    )
    args = cli.parse_args()
    if args.undo_on_peer and not args.groups:
        cli.error("Use --undo-on-peer with --groups.")
    if args.stale_move and not args.groups:
        cli.error("Use --stale-move with --groups.")
    if args.webkit and (
        args.mixed or not any(
            (args.preedit, args.fullscreen, args.device_sites, args.downloads, args.uploads, args.tools, args.reader, args.form_redirect)
        )
    ):
        cli.error("Use --webkit with --preedit, --reader, --fullscreen, --downloads, --uploads, --tools, --form-redirect or --device-sites.")
    if args.ladybird and args.device_sites and not os.getenv("MELLOW_FIXTURE_TLS"):
        cli.error("Use scripts/ladybird-window.sh --sites to test Secure cookies over HTTPS.")
    if args.webkit and args.device_sites and not os.getenv("MELLOW_FIXTURE_TLS"):
        cli.error("Use scripts/webkit-sites.sh to test Secure cookies over HTTPS.")
    if args.ladybird and (
        args.mixed or args.webkit or not (args.fullscreen or args.device_sites or args.preedit or args.reader)
    ):
        cli.error("Use --ladybird with --fullscreen, --preedit, --reader or --device-sites.")
    if (args.four_engines or args.ladybird) and not os.getenv("MELLOW_LADYBIRD"):
        cli.error("Use scripts/ladybird-window.sh to include Ladybird.")
    if (args.webkit or args.three_engines or args.four_engines) and not os.getenv("MELLOW_WEBKIT"):
        raise SystemExit("Set MELLOW_WEBKIT to the WebKitGTK helper.")
    if (
        args.mixed or args.ubo_picker or args.engine_inheritance or args.profile_rollback or args.linked
        or args.linked_history or args.retry_pane or args.three_engines or args.four_engines
    ) and not (
        os.getenv("MELLOW_GECKO") or (BIN / "gecko/firefox").is_file()
    ):
        raise SystemExit("Set MELLOW_GECKO to the private Gecko renderer.")
    if args.ladybird_preview:
        if args.mixed or not sys.platform.startswith("linux"):
            cli.error("Use --ladybird-preview on Linux, without --mixed.")
        for name in ("MELLOW_LADYBIRD_BROWSER", "MELLOW_LADYBIRD_DRIVER"):
            path = Path(os.environ.get(name, ""))
            if not (path.is_absolute() and path.is_file()):
                cli.error(f"Set {name} to an absolute file path.")
    signal.signal(signal.SIGTERM, interrupt)
    if not os.environ.get("MELLOW_CEF_OSR"):
        raise SystemExit("Set MELLOW_CEF_OSR or run with scripts/desktop-lab.sh.")
    with tempfile.TemporaryDirectory(prefix=test_directory_prefix("mellow-browser-")) as tmp:
        run = (
            exercise_quit
            if args.quit
            else exercise_engine_checks
            if args.engine_checks
            else partial(exercise_link, change_server=args.change_server)
            if args.link or args.change_server
            else partial(
                exercise_pointer,
                picker=args.ubo_picker,
                links=args.links,
                fullscreen=args.fullscreen,
                groups=args.groups,
                undo_on_peer=args.undo_on_peer,
                stale_move=args.stale_move,
                linked=args.linked,
                history=args.linked_history,
                retry_pane=args.retry_pane,
                three=args.three_engines,
                four=args.four_engines,
                webkit=args.webkit,
                ladybird=args.ladybird,
            )
            if args.organize
            or args.ubo_picker
            or args.links
            or args.fullscreen
            or args.groups
            or args.linked
            or args.linked_history
            or args.retry_pane
            or args.three_engines
            or args.four_engines
            else exercise_sidebar_timing
            if args.sidebar_timing
            else exercise_offline
            if args.offline
            else partial(exercise_form_redirect, webkit=args.webkit)
            if args.form_redirect
            else partial(exercise_history, cached=args.cached_draft)
            if args.history or args.cached_draft
            else exercise_switcher
            if args.switcher
            else exercise_finder_reorder
            if args.finder_reorder
            else exercise_search_history
            if args.search_history
            else exercise_ladybird_preview
            if args.ladybird_preview
            else exercise_cleanup
            if args.cleanup
            else exercise_stall
            if args.stall
            else partial(exercise_uploads, webkit=args.webkit)
            if args.uploads
            else partial(exercise_reader, webkit=args.webkit, ladybird=args.ladybird)
            if args.reader
            else partial(exercise_preedit, webkit=args.webkit, ladybird=args.ladybird)
            if args.preedit
            else exercise_login
            if args.login
            else exercise_capture
            if args.capture
            else exercise_dialogs
            if args.dialogs
            else exercise_address_close
            if args.address_close
            else partial(exercise_downloads, webkit=args.webkit)
            if args.downloads
            else exercise_profile_rollback
            if args.profile_rollback
            else partial(exercise_device_sites, webkit=args.webkit, ladybird=args.ladybird)
            if args.device_sites
            else exercise_persistent
            if args.persistent
            else partial(exercise_storage, packaged_ubo=args.packaged_ubo)
            if args.storage or args.packaged_ubo
            else partial(exercise_tools, webkit=args.webkit)
            if args.tools
            else exercise_isolated
            if args.isolated
            else exercise_session_lock
            if args.session_lock
            else exercise_protected
            if args.protected
            else exercise_large
            if args.large
            else exercise_zen_pair
            if args.zen_pair
            else exercise_zen_private
            if args.zen_private
            else exercise_zen
            if args.zen
            else exercise_incoming
            if args.incoming
            else exercise_new_tab_space
            if args.new_tab_space
            else exercise_engine_inheritance
            if args.engine_inheritance
            else exercise
        )
        run(Path(tmp), args.mixed)
