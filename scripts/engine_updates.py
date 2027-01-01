#!/usr/bin/env python3
"""Compare the engine versions pinned in this repository with upstream.

Each engine gets one state.

  current   Every pin is at or beyond the newest stable version.
  routine   A newer version exists. Upstream lists no security fix in between.
  security  A version after our pin fixes a security issue.
  urgent    Upstream says one of those fixes was exploited in the wild, or an
            advisory in between has critical impact.
  unknown   A pin or an upstream source could not be read. Never "current".
  system    The operating system supplies the engine. Nothing to compare.

Chrome's own release posts often list bugs rated Critical. They count as
security, and the report shows the number. Only exploitation makes Chromium
urgent. Otherwise nearly every Chromium update would be. Chromium is compared
with the extended CEF branch that we follow, never with Chrome's own version.

The files that build the engines are the only source of pinned versions.
engine_updates.json also pins the optional desktop connector for local builds.
"""

import argparse
import datetime
import html
import json
import os
import re
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from dataclasses import asdict, dataclass, field
from pathlib import Path

import engine_issues

HERE = Path(__file__).resolve().parent
RANK = {"system": 0, "current": 0, "routine": 1, "security": 2, "urgent": 3}
# Keep "exploit heap corruption via a crafted page" out. Nearly every memory
# bug is described that way.
EXPLOITED = re.compile(r"exploit[^.]{0,160}\bin the wild|exploited in an extremely", re.I)
LIMIT = 64 << 20


class PinError(Exception):
    """A pinned version is no longer where this script looks for it."""


class FeedError(Exception):
    """An upstream source is down or has changed shape."""


def number(version):
    if not re.fullmatch(r"\d+(\.\d+)*", version):
        raise ValueError(f"Unexpected version {version[:40]!r}")
    parts = [int(p) for p in version.split(".")]
    while len(parts) > 1 and not parts[-1]:
        parts.pop()
    return tuple(parts)


def checked(version):
    """Return a version from upstream, but only if it looks like one."""
    number(version)
    return version


@dataclass
class Pin:
    label: str
    path: str
    version: str


@dataclass
class Result:
    engine: str
    state: str
    pins: list = field(default_factory=list)
    pinned: str = ""
    target: str = ""
    # What can be built today, such as the newest CEF release and whether the
    # cef crate supports it. A change here is worth a notification.
    ready: str = ""
    notes: list = field(default_factory=list)
    links: list = field(default_factory=list)


# Pins


PASSWORD_SDK = "github.com/1password/onepassword-sdk-go"


def check_password_pins(root, pin, toolchain):
    """Check local inputs only. Never query feeds or download a Go toolchain."""
    folder = root / "helpers/passwords"
    mod = (folder / "go.mod").read_text()
    sums = (folder / "go.sum").read_text().splitlines()
    if toolchain != pin["go"] or re.findall(r"^go\s+(\S+)", mod, re.M) != [pin["language"]]:
        raise PinError("Check the Go toolchain and language version.")
    versions = re.findall(rf"^[ \t]*(?:require\s+)?{re.escape(PASSWORD_SDK)}\s+(\S+)", mod, re.M)
    if versions != [pin["sdk"]] or re.search(r"^\s*replace\b", mod, re.M):
        raise PinError("Check the SDK requirement in go.mod.")
    module = f"{PASSWORD_SDK} {pin['sdk']} "
    if [line for line in sums if line.startswith(module)] != [module + pin["checksum"]]:
        raise PinError("Check the SDK checksum in go.sum.")


def password_pins(root):
    pin = json.loads((root / "scripts/engine_updates.json").read_text())["passwords"]
    version = subprocess.check_output(
        ["go", "env", "GOVERSION"], text=True, cwd=root,
        env={**os.environ, "GOTOOLCHAIN": "local", "GOWORK": "off", "GOTELEMETRY": "off"},
    ).strip()
    check_password_pins(root, pin, version)
    return pin


class Tree:
    """Search the files that can hold a pin, skipping tests and build output."""

    ROOTS = ("helpers", "scripts", "android", "resources")
    SKIP = {"target", "build", "tests", "test", "node_modules", "fixtures"}
    KINDS = {".json", ".toml", ".lock", ".py", ".sh", ".ps1", ".kt", ".kts", ".rs", ".gradle"}

    def __init__(self, root):
        self.files = {}
        for top in self.ROOTS:
            for folder, names, files in os.walk(Path(root) / top):
                names[:] = sorted(n for n in names if n not in self.SKIP and n[0] != ".")
                for name in sorted(files):
                    path = Path(folder) / name
                    # prior.py and friends pin old versions for upgrade tests.
                    if path.suffix not in self.KINDS or name.startswith(("prior", "engine_")):
                        continue
                    if path.stat().st_size < 1 << 20:
                        key = path.relative_to(root).as_posix()
                        self.files[key] = path.read_text("utf-8", "replace")

    def find(self, label, pattern, under, containing="", required=True):
        pins = []
        for path, text in self.files.items():
            if not path.startswith(under) or containing not in text:
                continue
            # A file can also hold the previous version for an upgrade test.
            versions = [m.replace("%2B", "+") for m in re.findall(pattern, text, re.M)]
            if versions:
                pins.append(Pin(label, path, max(versions, key=number)))
        if required and not pins:
            raise PinError(f"{label}: nothing under {under} matches {pattern}")
        return pins

    def document(self, label, under, *keys):
        """Return the path and value of a key in whichever JSON file has it."""
        for path, text in self.files.items():
            if path.startswith(under) and path.endswith(".json"):
                try:
                    value = json.loads(text)
                    for key in keys:
                        value = value[key]
                except (ValueError, KeyError, TypeError):
                    continue
                return path, value
        raise PinError(f"{label}: no JSON file under {under} has the key {'.'.join(keys)}")


def lowest(pins):
    return min((p.version for p in pins), key=number)


# Upstream sources


class Feeds:
    def __init__(self, token=None):
        self.token = token
        self.cache = {}
        self.locks = {}
        self.guard = threading.Lock()

    def text(self, url):
        with self.guard:
            lock = self.locks.setdefault(url, threading.Lock())
        with lock:
            if url not in self.cache:
                self.cache[url] = self.fetch(url)
            return self.cache[url]

    def json(self, url):
        try:
            return json.loads(self.text(url))
        except ValueError:
            raise FeedError(f"{url} did not return JSON") from None

    def fetch(self, url, tries=3):
        token = self.token if url.startswith("https://api.github.com/") else None
        for attempt in range(1, tries + 1):
            request = urllib.request.Request(url, headers={"User-Agent": "engine-updates"})
            if token:
                # Unredirected, so that no other host ever receives the token.
                request.add_unredirected_header("Authorization", f"Bearer {token}")
            try:
                with urllib.request.urlopen(request, timeout=30) as response:
                    body = response.read(LIMIT + 1)
                if len(body) > LIMIT:
                    raise FeedError(f"{url} is too large")
                return body.decode("utf-8")
            except urllib.error.HTTPError as error:
                error.close()
                reason, final = f"HTTP {error.code}", error.code < 500 and error.code != 429
                if token and error.code in (401, 403, 404):
                    # An Actions token can be refused on another repository's
                    # public data that anyone may read without one.
                    token, final = None, False
            except (OSError, UnicodeDecodeError) as error:
                reason, final = type(error).__name__, False
            if final or attempt == tries:
                raise FeedError(f"{url} failed ({reason})")
            time.sleep(2 * attempt)


def plain(markup):
    return " ".join(html.unescape(re.sub(r"<[^>]+>", " ", markup)).split())


def between(version, pinned, target):
    return number(pinned) < number(version) <= number(target)


# Chromium

CHROME = "https://versionhistory.googleapis.com/v1/chrome/platforms"
POSTS = "https://chromereleases.googleblog.com/feeds/posts/default/-/Desktop%20Update/Stable%20updates"
EXTENDED_POSTS = "https://chromereleases.googleblog.com/feeds/posts/default/-/Desktop%20Update/Extended%20Stable%20updates"
SCHEDULE = "https://chromiumdash.appspot.com/fetch_milestone_schedule"
CEF_INDEX = "https://cef-builds.spotifycdn.com/index.json"
CEF_CRATE = "https://crates.io/api/v1/crates/cef"
CEF_PLATFORMS = ("linux64", "windows64", "macosarm64", "macosx64")


def chrome_stable(feed):
    """The newest version most users of one platform receive.

    The stable channel also lists versions offered to a fraction of a percent
    of users, such as the next milestone's early stable release.
    """
    versions = [r["version"] for r in feed["releases"] if r["fraction"] >= 0.5]
    if not versions:
        raise FeedError("Chrome's version history lists no full stable release")
    return max(versions, key=number)


# CEF follows every second Chromium milestone. From 152 on, every fourth one is
# an extended branch with eight weeks of security fixes. The others get no fixes
# once the next is out, so Mellow Next only follows extended branches.
# https://chromiumembedded.github.io/cef/branches_and_building
FIRST_EXTENDED, EXTENDED_STEP, NOTICE_DAYS = 152, 4, 14


def milestone(version):
    return number(version)[0]


def extended(branch):
    return branch >= FIRST_EXTENDED and branch % EXTENDED_STEP == 0


def followed_branch(pinned, chrome, builds):
    """The extended branch that our builds should be on today."""
    # A pin between two extended branches can only move up. The profiles of a
    # newer Chromium don't open in an older one.
    branches = {-(-milestone(pinned) // EXTENDED_STEP) * EXTENDED_STEP}
    branches |= {b for b in (milestone(version) for version in (chrome, *builds)) if extended(b)}
    return max(branches)


def stable_date(feeds, branch):
    """When Chrome plans to release a milestone to everyone."""
    schedule = feeds.json(f"{SCHEDULE}?mstone={branch}")["mstones"][0]
    if schedule["mstone"] != branch:
        raise FeedError(f"The Chrome schedule has no milestone {branch}")
    return datetime.date.fromisoformat(schedule["stable_date"][:10])


def chrome_posts(feed):
    posts = []
    for entry in feed["feed"].get("entry", []):
        text = plain(entry["content"]["$t"])
        versions = re.findall(r"\b\d{2,3}\.0\.\d{4,5}\.\d+\b", text)
        link = next(l["href"] for l in entry["link"] if l["rel"] == "alternate")
        if not versions or not link.startswith("https://chromereleases.googleblog.com/"):
            continue
        count = re.search(r"includes? (\d+) security fix", text)
        cves = set(re.findall(r"CVE-\d{4}-\d+", text))
        posts.append({
            "version": max(versions, key=number),
            "link": link,
            "fixes": int(count[1]) if count else len(cves),
            "critical": len(re.findall(r"\bCritical\s+CVE-", text)),
            "exploited": bool(EXPLOITED.search(text)),
            "cves": cves,
            "wild": exploited_cves(text),
        })
    return posts


def exploited_cves(text):
    """The CVE numbers in the sentences about exploits in the wild."""
    found = set()
    for match in EXPLOITED.finditer(text):
        start = text.rfind(". ", 0, match.start()) + 1
        found.update(re.findall(r"CVE-\d{4}-\d+", text[start:match.end()]))
    return found


def posts_since(feeds, pinned, source=POSTS):
    """Read release posts back to our pin. Say whether we got that far."""
    posts, start = [], 1
    for _ in range(6):
        feed = feeds.json(f"{source}?alt=json&max-results=25&start-index={start}")
        entries = len(feed["feed"].get("entry", []))
        found = chrome_posts(feed)
        if start == 1 and not found:
            raise FeedError("The Chrome Releases feed has no stable desktop posts")
        posts += found
        if any(number(p["version"]) <= number(pinned) for p in found):
            return posts, True
        if not entries:
            break
        # The feed caps its size and returns fewer posts than requested. Its
        # own "next" link skips the posts it left out.
        start += entries
    return posts, False


def cef_builds(index):
    """Chromium version to CEF version, for stable builds on every platform."""
    common = None
    for platform in CEF_PLATFORMS:
        builds = {
            b["chromium_version"]: b["cef_version"]
            for b in index[platform]["versions"]
            if b["channel"] == "stable"
        }
        common = builds if common is None else {k: v for k, v in common.items() if k in builds}
    if not common:
        raise FeedError("The CEF index lists no stable builds")
    return common


def chromium_pins(tree, index):
    path = "helpers/cef/sdk.json"
    try:
        version = str(json.loads(tree.files[path])["version"])
    except (KeyError, TypeError, ValueError):
        raise PinError(f"CEF downloads: no version in {path}") from None
    built = re.fullmatch(r"([\d.]+)\+g\w+\+chromium-([\d.]+)", version)
    if not built:
        raise PinError(f"CEF downloads: unexpected version in {path}")
    pins = [Pin(f"CEF {built[1]}", path, built[2])]
    crates = tree.find(
        "cef crate", r'^name = "cef"\nversion = "[\d.]+\+([\d.]+)"', "helpers/cef/"
    )
    for pin in crates:
        known = [
            b["chromium_version"]
            for platform in CEF_PLATFORMS
            for b in index[platform]["versions"]
            if b["cef_version"].startswith(pin.version + "+")
        ]
        if not known:
            raise FeedError(f"The CEF index no longer lists CEF {pin.version} from {pin.path}")
        pins.append(Pin(f"cef crate (CEF {pin.version})", pin.path, known[0]))
    return pins


def missing_fixes(feeds, pinned, branch):
    """Chrome posts with fixes that our pin lacks, and whether we read them all.

    On an extended branch, its own release posts count. Newer milestones only
    count when they report an exploited bug that no extended release has fixed.
    """
    stable, complete = posts_since(feeds, pinned)
    newer = [p for p in stable if number(p["version"]) > number(pinned)]
    if milestone(pinned) != branch:
        return newer, complete
    fixed, reached = posts_since(feeds, pinned, EXTENDED_POSTS)
    # In the first weeks, both channels announce the same versions.
    branch_posts = {p["version"]: p for p in fixed + stable if milestone(p["version"]) == branch}
    known = set().union(*(p["cves"] for p in branch_posts.values()))
    return [p for v, p in branch_posts.items() if number(v) > number(pinned)] + [
        {**p, "unfixed": True} for p in newer
        if milestone(p["version"]) != branch and p["exploited"] and not (p["wild"] and p["wild"] <= known)
    ], complete and reached


def newest_build(feeds, builds, branch, result):
    """Describe what CEF offers on our branch. Return its Chromium version."""
    ours = {c: v for c, v in builds.items() if milestone(c) == branch}
    if not ours:
        result.ready = "none"
        result.notes.append(
            f"CEF {branch} has no stable build for all platforms yet. "
            "You get a comment here when it appears."
        )
        return ""
    best = max(ours, key=number)
    cef = checked(ours[best].split("+")[0])
    crates = [
        checked(v["num"].split("+")[0]) for v in feeds.json(CEF_CRATE)["versions"]
        if not v["yanked"] and v["num"].endswith("+" + cef)
    ]
    result.ready = f"cef-{cef}" + ("-crate" if crates else "")
    result.notes.append(f"Newest stable CEF {branch} for all platforms: {cef} with Chromium {best}.")
    result.notes.append(
        f"The cef crate supports it in {max(crates, key=number)}." if crates
        else "No release of the cef crate supports it yet."
    )
    return best


def chromium(tree, feeds, _, today=None):
    index = feeds.json(CEF_INDEX)
    pins = chromium_pins(tree, index)
    pinned = lowest(pins)
    query = "releases?filter=endtime=none&order_by=version%20desc&pageSize=50"
    stable = {
        p: chrome_stable(feeds.json(f"{CHROME}/{p}/channels/stable/versions/all/{query}"))
        for p in ("linux", "win64", "mac_arm64", "mac")
    }
    chrome = max(stable.values(), key=number)
    builds = cef_builds(index)
    branch = followed_branch(pinned, chrome, builds)
    result = Result("chromium", "current", pins, pinned)
    result.notes.append(
        "Chrome stable: " + ", ".join(f"{name} {version}" for name, version in stable.items())
    )
    if milestone(chrome) != branch:
        why = "CEF skips odd milestones" if milestone(chrome) % 2 else "it is not an extended branch"
        result.notes.append(f"Chrome {milestone(chrome)} is not applicable: {why}. We follow {branch}.")

    best = newest_build(feeds, builds, branch, result)
    result.target = best if best and number(best) > number(pinned) else pinned
    behind = result.target != pinned
    if milestone(pinned) != branch:
        result.target, behind = best or str(branch), True
        result.notes.append(f"CEF {milestone(pinned)} gets few or no security fixes now.")

    posts, complete = missing_fixes(feeds, pinned, branch)
    wild = [p for p in posts if p["exploited"]]
    if wild:
        result.state = "urgent"
        if not behind:
            # CEF has nothing newer. Name what we wait for.
            ready = [p["version"] for p in wild if not p.get("unfixed")]
            result.target = max(ready, key=number) if ready else f"a CEF {branch} build with the fix"
            result.notes.append("CEF has no build with this fix yet.")
    elif behind:
        result.state = "security" if any(p["fixes"] for p in posts) else "routine"
    for p in posts:
        text = f"Chrome {p['version']}: {p['fixes']} security fixes, {p['critical']} rated Critical"
        if p["exploited"]:
            text += ", with an exploit in the wild"
        if p.get("unfixed"):
            text += f". Chrome {branch} has no fix for it yet"
        result.links.append((text, p["link"]))
    if posts and not behind and not wild:
        result.notes.append("CEF has no build with these fixes yet.")
    if not complete:
        result.notes.append("The release posts did not reach back to our pin. Older ones may list more fixes.")

    today = today or datetime.datetime.now(datetime.timezone.utc).date()
    following = branch if milestone(chrome) < branch else branch + EXTENDED_STEP
    due = stable_date(feeds, following)
    result.notes.append(f"Chrome {following}, the next extended branch, is due on {due}.")
    if following != branch and due - today <= datetime.timedelta(days=NOTICE_DAYS):
        result.notes.append(f"Prepare the move to CEF {following} now. CEF {branch} gets few fixes after that date.")
        if result.state == "current":
            result.state, result.target, result.ready = "routine", str(following), "none"
        else:
            result.ready += f", {following} due"
    result.links.append(("CEF builds", "https://cef-builds.spotifycdn.com/index.html"))
    return result


# Mozilla

PRODUCT = "https://product-details.mozilla.org/1.0"
MFSA = "https://www.mozilla.org/en-US/security/known-vulnerabilities/firefox/"
MAVEN = "https://maven.mozilla.org/maven2/org/mozilla/geckoview"


def mozilla_advisories(page):
    """Map each Firefox version to its advisories and their impact."""
    parts = re.split(r'<h3 id="firefox(\d[\d.]*)"', page)
    found = {}
    for version, section in zip(parts[1::2], parts[2::2]):
        found[version] = re.findall(
            r'/security/advisories/(mfsa\d{4}-\d+)/.*?class="level (\w+)"', section, re.S
        )
    if len([v for v in found.values() if v]) < 10:
        raise FeedError("Mozilla's advisory page has changed shape")
    return found


def mozilla_class(feeds, result, pinned, target):
    """Classify the Firefox releases after one version, up to another."""
    state = "routine"
    for version, items in mozilla_advisories(feeds.text(MFSA)).items():
        if not between(version, pinned, target):
            continue
        for name, impact in items:
            link = f"https://www.mozilla.org/en-US/security/advisories/{name}/"
            exploited = bool(EXPLOITED.search(plain(feeds.text(link))))
            text = f"Firefox {version}: {name}, {impact} impact"
            result.links.append((text + (", exploited in the wild" if exploited else ""), link))
            state = max(
                state, "urgent" if exploited or impact == "critical" else "security", key=RANK.get
            )
    return state


def gecko(tree, feeds, _):
    source = r"archive.mozilla.org/pub/firefox/releases/"
    pins = tree.find("Gecko helper", r'^VERSION = "(\d[\d.]*)"', "helpers/gecko/", source)
    pins += tree.find(
        "Firefox test download", rf"{source}(\d[\d.]*)/", "scripts/", required=False
    )
    pinned = lowest(pins)
    versions = feeds.json(f"{PRODUCT}/firefox_versions.json")
    target = versions["LATEST_FIREFOX_VERSION"]
    result = Result("gecko", "current", pins, pinned, target)
    esr = checked(versions["FIREFOX_ESR"].removesuffix("esr"))
    result.notes.append(f"Firefox ESR: {esr}")
    if number(target) > number(pinned):
        result.state = mozilla_class(feeds, result, pinned, target)
        result.links.append((
            f"Firefox {target} release notes",
            f"https://www.mozilla.org/en-US/firefox/{target}/releasenotes/",
        ))
    return result


def firefox_of(build, history, latest):
    """The Firefox release a GeckoView build belongs to.

    GeckoView versions hold a major version and a build time. Mozilla builds a
    release a few days before its date, so take the first release of that major
    version on or after the build date.
    """
    major, stamp = build.split(".")[0], build.split(".")[-1]
    day = f"{stamp[:4]}-{stamp[4:6]}-{stamp[6:8]}"
    releases = [v for v, date in history.items() if v.split(".")[0] == major and date >= day]
    return min(releases, key=number) if releases else latest


def geckoview(tree, feeds, _):
    artifacts = tree.find("GeckoView", r"org\.mozilla\.geckoview:geckoview[\w-]*:(\d[\d.]*)", "android/")
    pinned = lowest(artifacts)
    path = artifacts[0].path
    artifact = re.search(r"org\.mozilla\.geckoview:(geckoview[\w-]*):", tree.files[path])[1]
    url = f"{MAVEN}/{artifact}/maven-metadata.xml"
    builds = re.findall(r"<version>(\d+\.\d+\.\d{14})</version>", feeds.text(url))
    if not builds:
        raise FeedError(f"{url} lists no versions")
    target = max(builds, key=number)
    result = Result("geckoview", "current", artifacts, pinned, target)
    if number(target) > number(pinned):
        history = {
            **feeds.json(f"{PRODUCT}/firefox_history_major_releases.json"),
            **feeds.json(f"{PRODUCT}/firefox_history_stability_releases.json"),
        }
        history = {v: d for v, d in history.items() if re.fullmatch(r"\d+(\.\d+)+", v)}
        latest = feeds.json(f"{PRODUCT}/firefox_versions.json")["LATEST_FIREFOX_VERSION"]
        old, new = (firefox_of(v, history, latest) for v in (pinned, target))
        result.notes.append(f"By build date, this moves from Firefox {old} to {new}.")
        result.state = mozilla_class(feeds, result, old, new)
        result.links.append(("GeckoView builds", f"{MAVEN}/{artifact}/"))
    return result


# The uBlock Origin scriptlet library and Ladybird

GITHUB = "https://api.github.com/repos"


def github_class(feeds, repository, result, releases=()):
    """Classify by GitHub security advisories and the releases' own notes."""
    state = "routine"
    site = f"https://github.com/{repository}"
    for advisory in feeds.json(f"{GITHUB}/{repository}/security-advisories?per_page=100"):
        patched = [
            v["patched_versions"] for v in advisory["vulnerabilities"]
            if re.fullmatch(r"\d+(\.\d+)+", v["patched_versions"] or "")
        ]
        if not any(between(v, result.pinned, result.target) for v in patched):
            continue
        name, severity = advisory["ghsa_id"], advisory["severity"]
        if not re.fullmatch(r"GHSA(-\w{4}){3}", name) or severity not in {"low", "medium", "high", "critical"}:
            raise FeedError(f"{site} has an advisory in an unexpected form")
        exploited = bool(EXPLOITED.search(advisory["description"] or ""))
        text = f"{name}, {severity} severity" + (", exploited in the wild" if exploited else "")
        result.links.append((text, f"{site}/security/advisories/{name}"))
        state = max(state, "urgent" if exploited or severity == "critical" else "security", key=RANK.get)
    for release in releases:
        if re.search(r"^#+ Security\b|\bCVE-\d{4}-\d+|\bvulnerabilit", release["body"] or "", re.M | re.I):
            state = max(state, "security", key=RANK.get)
            tag = checked(release["tag_name"])
            result.links.append((f"{tag} notes list security fixes", f"{site}/releases/tag/{tag}"))
    return state


def stable_releases(feeds, repository):
    found = [
        r for r in feeds.json(f"{GITHUB}/{repository}/releases?per_page=100")
        if not r["draft"] and not r["prerelease"] and re.fullmatch(r"\d+(\.\d+)+", r["tag_name"])
    ]
    if not found:
        raise FeedError(f"{repository} lists no stable releases")
    return found


def github_update(feeds, repository, result):
    if number(result.target) > number(result.pinned):
        releases = [
            r for r in stable_releases(feeds, repository)
            if between(r["tag_name"], result.pinned, result.target)
        ]
        result.state = github_class(feeds, repository, result, releases)
        result.links.append((
            f"Release {result.target}",
            f"https://github.com/{repository}/releases/tag/{result.target}",
        ))
    return result


UBLOCK = "gorhill/uBlock"


def ublock_library(tree, feeds, _):
    """The filter lists rely on the scriptlets of a recent uBlock Origin."""
    path = "resources/ublock/pin.json"
    try:
        pin = json.loads(tree.files[path])
        pins = [Pin(f"Library from {pin['commit'][:12]}", path, checked(pin["release"]))]
    except (KeyError, TypeError, ValueError):
        raise PinError(f"Scriptlet library: no commit and release in {path}") from None
    # Android also ships the signed add-on until its own blocker replaces it.
    pins += tree.find(
        "Signed add-on on Android",
        r"addons\.mozilla\.org/firefox/downloads/file/\d+/ublock_origin-([\w.]+?)\.xpi",
        "android/",
        required=False,
    )
    target = max((r["tag_name"] for r in stable_releases(feeds, UBLOCK)), key=number)
    return github_update(
        feeds, UBLOCK, Result("ublock-library", "current", pins, lowest(pins), target)
    )


LADYBIRD = "LadybirdBrowser/ladybird"


def ladybird_windows(tree, feeds, _):
    pins = tree.find(
        "Official Windows build", r'^VERSION = "(\d{4}\.\d+\.\d+)"', "scripts/", "download.ladybird.org"
    )
    pins += tree.find(
        "Staged Windows build", r"windows-ladybird/(\d{4}\.\d+\.\d+)", "scripts/", required=False
    )
    releases = [
        r["version"] for r in feeds.json("https://download.ladybird.org/releases.json")["releases"]
        if any(d["platform"] == "Windows" for d in r["downloads"])
    ]
    if not releases:
        raise FeedError("Ladybird lists no Windows downloads")
    target = max(releases, key=number)
    return github_update(
        feeds, LADYBIRD, Result("ladybird-windows", "current", pins, lowest(pins), target)
    )


def ladybird_lab(tree, feeds, policy, today=None):
    path, revision = tree.document("Ladybird snapshot", "helpers/ladybird/", "snapshot", "revision")
    if not re.fullmatch(r"[0-9a-f]{40}", str(revision)):
        raise PinError(f"Ladybird snapshot: unexpected snapshot.revision in {path}")
    commit = feeds.json(f"{GITHUB}/{LADYBIRD}/commits/{revision}")
    date = datetime.date.fromisoformat(commit["commit"]["committer"]["date"][:10])
    today = today or datetime.datetime.now(datetime.timezone.utc).date()
    limit = policy["max_age_days"]
    old = (today - date).days > limit
    # The target must not change from day to day, or every run would notify.
    return Result(
        "ladybird-lab", "routine" if old else "current",
        [Pin("Ladybird snapshot", path, revision[:12])], revision[:12],
        f"a snapshot less than {limit} days old" if old else revision[:12],
        notes=[f"The pinned commit is from {date}. The lab follows master, so only its age counts."],
        links=[("Commits since our snapshot", f"https://github.com/{LADYBIRD}/compare/{revision[:12]}...master")],
    )


# Engines from the operating system

WEBKITGTK = "https://webkitgtk.org"


def webkitgtk(tree, feeds, _):
    pins = tree.find("Minimum in the helper", r'atleast_version\("([\d.]+)"\)', "helpers/webkit/", "webkitgtk")
    pins += tree.find(
        "Minimum in scripts", r"--atleast-version=([\d.]+) webkitgtk", "scripts/", required=False
    )
    pinned = lowest(pins)
    tarballs = set(re.findall(r'href="webkitgtk-(\d+\.\d+\.\d+)\.tar\.xz"', feeds.text(f"{WEBKITGTK}/releases/")))
    # Odd minor versions are development releases.
    stable = [v for v in tarballs if int(v.split(".")[1]) % 2 == 0]
    if not stable:
        raise FeedError("The WebKitGTK release list has changed shape")
    target = max(stable, key=number)
    result = Result("webkitgtk", "current", pins, pinned, target)
    if number(target) <= number(pinned):
        return result
    result.state = "routine"
    names = re.findall(r'href="/security/(WSA-\d{4}-\d{4})\.html"', feeds.text(f"{WEBKITGTK}/security.html"))
    if not names:
        raise FeedError("The WebKitGTK advisory list has changed shape")
    for name in list(dict.fromkeys(names))[:12]:
        link = f"{WEBKITGTK}/security/{name}.html"
        issues = re.split(r"(?=CVE-\d{4}-\d+ Versions affected)", plain(feeds.text(link)))[1:]
        fixed = [(re.search(r"WebKitGTK[^.]*? before (\d+(?:\.\d+)+)", i), i) for i in issues]
        if not any(m for m, _ in fixed):
            raise FeedError(f"{link} has changed shape")
        newer = [i for m, i in fixed if m and between(m[1], pinned, target)]
        if not newer:
            break
        exploited = any(EXPLOITED.search(i) for i in newer)
        text = f"{name}: {len(newer)} fixes after our minimum"
        result.links.append((text + (", exploited in the wild" if exploited else ""), link))
        result.state = max(result.state, "urgent" if exploited else "security", key=RANK.get)
    return result


def android_webview(tree, feeds, _):
    query = "releases?filter=endtime=none&order_by=version%20desc&pageSize=50"
    feed = feeds.json(f"{CHROME}/webview/channels/stable/versions/all/{query}")
    return Result("android-webview", "system", target=chrome_stable(feed), notes=[
        "Android updates it through Google Play. The app has no minimum version to raise."])


def wkwebview(tree, feeds, _):
    return Result("wkwebview", "system", notes=[
        "macOS, iOS and iPadOS update it. Nothing is compared."])


CHECKS = {
    "chromium": chromium,
    "ublock-library": ublock_library,
    "gecko": gecko,
    "geckoview": geckoview,
    "ladybird-windows": ladybird_windows,
    "ladybird-lab": ladybird_lab,
    "webkitgtk": webkitgtk,
    "android-webview": android_webview,
    "wkwebview": wkwebview,
}


def check(engine, tree, feeds, policy):
    try:
        return CHECKS[engine](tree, feeds, policy)
    except PinError as error:
        reason = f"Pin not found. {error}"
    except FeedError as error:
        reason = f"Upstream unavailable. {error}"
    except (ValueError, KeyError, TypeError, IndexError, AttributeError, StopIteration) as error:
        # Keep upstream text out of public reports. The type is enough to debug.
        reason = f"An upstream source has an unexpected form ({type(error).__name__})."
    return Result(engine, "unknown", notes=[reason])


def check_all(root, feeds, plan):
    tree = Tree(root)
    if set(plan["engines"]) != set(CHECKS):
        raise SystemExit("engine_updates.json and engine_updates.py list different engines.")
    with ThreadPoolExecutor(8) as pool:
        return list(pool.map(lambda e: check(e, tree, feeds, plan["engines"][e]), CHECKS))


# Report


def title(result, policy):
    return f"Engine update: {policy['name']} {result.pinned} → {result.target} ({result.state})"


def steps(policy, places, repository):
    lines = []
    for step in policy["steps"]:
        lines += [f"**{step['what']}** · {places[step['where']]} · Time: {step['time']}", "", "```sh"]
        lines += step.get("run", [])
        for inputs in step.get("inputs", []):
            flags = "".join(f" -f {k}={v}" for k, v in inputs.items())
            repo = f" --repo {repository}" if repository else ""
            lines.append(f"gh workflow run {step['workflow']}{repo} --ref master{flags}")
        lines += ["```", ""]
        if "workflow" in step and repository:
            link = f"https://github.com/{repository}/actions/workflows/{step['workflow']}"
            lines += [f"Or open [Run workflow]({link}).", ""]
    return lines


def details(result, policy, places, repository):
    lines = ["| Pin | File | Version |", "|---|---|---|"]
    lines += [f"| {p.label} | `{p.path}` | {p.version} |" for p in result.pins]
    lines += ["", f"Upstream: **{result.target}**", ""]
    lines += [f"- {note}" for note in result.notes]
    lines += [f"- [{text}]({link})" for text, link in result.links]
    if result.state in ("routine", "security", "urgent") and policy["steps"]:
        lines += ["", "### What to rebuild", "", "Update the pins above first, unless a step below does that. Notices and tests repeat some of these versions, so search for the old one.", ""]
        lines += steps(policy, places, repository)
        if repository:
            lines.append(f"See [the build notes](https://github.com/{repository}/blob/master/{policy['docs']}).")
    return "\n".join(lines).rstrip() + "\n"


def report(results, plan, repository):
    lines = ["# Engine updates", "", "| Engine | Pinned | Upstream | State |", "|---|---|---|---|"]
    for r in results:
        name = plan["engines"][r.engine]["name"]
        lines.append(f"| {name} | {r.pinned or '–'} | {r.target or '–'} | {r.state} |")
    for r in results:
        policy = plan["engines"][r.engine]
        lines += ["", f"## {policy['name']}: {r.state}", ""]
        if r.pins:
            lines.append(details(r, policy, plan["places"], repository).rstrip())
        else:
            lines += [f"- {note}" for note in r.notes]
    return "\n".join(lines) + "\n"


def main():
    cli = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    cli.add_argument("--passwords", action="store_true", help="check only local password helper pins")
    cli.add_argument("--dry-run", action="store_true", help="show what would happen to the issues")
    cli.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY"), help="OWNER/NAME of the issues")
    cli.add_argument("--root", type=Path, default=HERE.parent, help="repository to read the pins from")
    cli.add_argument("--summary", type=Path, help="append the Markdown report to this file")
    cli.add_argument("--json", type=Path, help="write the results to this file")
    options = cli.parse_args()
    if options.passwords:
        try:
            pin = password_pins(options.root)
        except (PinError, OSError, subprocess.CalledProcessError) as error:
            sys.exit(str(error))
        print(f"{pin['go']} · {PASSWORD_SDK} {pin['sdk']}")
        return
    if options.repo and not re.fullmatch(r"[\w.-]+/[\w.-]+", options.repo):
        cli.error("--repo takes OWNER/NAME")
    token = os.environ.get("GITHUB_TOKEN")
    if not options.dry_run and not (token and options.repo and os.environ.get("GITHUB_ACTIONS") == "true"):
        # The next run only recognizes issues that the workflow opened.
        cli.error("only the GitHub workflow changes issues. Add --dry-run")

    plan = json.loads((HERE / "engine_updates.json").read_text("utf-8"))
    results = check_all(options.root, Feeds(token), plan)
    text = report(results, plan, options.repo)
    if options.json:
        options.json.write_text(json.dumps([asdict(r) for r in results], indent=2) + "\n", "utf-8")

    def publish(text):
        print(text)
        if options.summary:
            with options.summary.open("a", encoding="utf-8") as out:
                out.write(text + "\n")

    # Publish first, so a failing issue API never hides the report.
    publish(text)
    api = engine_issues.GitHub(options.repo, token, options.dry_run) if options.repo else None
    log = engine_issues.sync(results, plan, api, options.repo, title, details)
    publish("\n".join(["## Issues" + (" (dry run)" if options.dry_run else ""), "", *log]))
    unknown = [plan["engines"][r.engine]["name"] for r in results if r.state == "unknown"]
    if unknown:
        # A red run is the alarm for a check that stopped working.
        sys.exit("Could not check " + ", ".join(unknown) + ".")


if __name__ == "__main__":
    main()
