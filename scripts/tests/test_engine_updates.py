import copy
import datetime
import io
import json
import re
import sys
import tempfile
import unittest
import urllib.error
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import engine_issues as issues
import engine_updates as engines

# Trimmed copies of real responses from 1 January 2027.
RECORDED = Path(__file__).with_name("fixtures") / "engine-updates"
PLAN = json.loads((ROOT / "scripts/engine_updates.json").read_text("utf-8"))
SNAPSHOT = "ebac2eb1103983c7835847bcf6be3c62067b50bb"
PRODUCT = engines.PRODUCT
SOURCES = (
    (f"{engines.CHROME}/linux/", "chrome-linux.json"),
    (f"{engines.CHROME}/win64/", "chrome-win64.json"),
    (f"{engines.CHROME}/mac", "chrome-mac_arm64.json"),
    (f"{engines.CHROME}/webview/", "chrome-webview.json"),
    (engines.EXTENDED_POSTS, "chrome-extended-posts.json"),
    (engines.POSTS, "chrome-posts.json"),
    (engines.SCHEDULE, "chrome-schedule.json"),
    (engines.CEF_INDEX, "cef-index.json"),
    (engines.CEF_CRATE, "cef-crate.json"),
    (f"{PRODUCT}/firefox_versions.json", "firefox-versions.json"),
    (f"{PRODUCT}/firefox_history_major", "firefox-major.json"),
    (f"{PRODUCT}/firefox_history_stability", "firefox-stability.json"),
    (engines.MFSA, "mozilla-advisories.html"),
    ("https://www.mozilla.org/en-US/security/advisories/", "mozilla-advisory.html"),
    (engines.MAVEN, "geckoview.xml"),
    (f"{engines.GITHUB}/gorhill/uBlock/releases", "ublock-releases.json"),
    (f"{engines.GITHUB}/gorhill/uBlock/security-advisories", "ublock-security.json"),
    ("https://download.ladybird.org/releases.json", "ladybird-releases.json"),
    (f"{engines.GITHUB}/LadybirdBrowser/ladybird/releases", "ladybird-github.json"),
    (f"{engines.GITHUB}/LadybirdBrowser/ladybird/security-advisories", "ladybird-security.json"),
    (f"{engines.GITHUB}/LadybirdBrowser/ladybird/commits/", "ladybird-commit.json"),
    (f"{engines.WEBKITGTK}/releases/", "webkitgtk-releases.html"),
    (f"{engines.WEBKITGTK}/security.html", "webkitgtk-security.html"),
)


class Recorded(engines.Feeds):
    """Answer from the recordings. Replace or break single sources."""

    def __init__(self, **changed):
        super().__init__()
        self.changed = changed

    def fetch(self, url, tries=3):
        if url.startswith(f"{engines.WEBKITGTK}/security/"):
            name = url.rsplit("/", 1)[1]
        else:
            name = next(name for start, name in SOURCES if url.startswith(start))
        if name.endswith("-posts.json") and "start-index=1" not in url.split("&"):
            return '{"feed": {}}'
        value = self.changed.get(re.sub(r"\W", "_", name), (RECORDED / name).read_text("utf-8"))
        if name == "chrome-schedule.json" and isinstance(value, str) and value[0] == "{" and len(value) > 2:
            value = json.loads(value)[url.rsplit("=", 1)[1]]
        if isinstance(value, Exception):
            raise value
        return value if isinstance(value, str) else json.dumps(value)


def recording(name):
    return json.loads((RECORDED / name).read_text("utf-8"))


def repository(root, chromium="158.0.8127.108", cef="158.0.7", crate=None, gecko="162.0.2",
               view="162.0.20261218144139", library="1.78.2", android=None,
               ladybird="2026.53.0", webkit="2.54.6"):
    """Write the smallest tree that holds every pin."""
    addon = "https://addons.mozilla.org/firefox/downloads/file/1/ublock_origin-{}.xpi"
    files = {
        "helpers/cef/sdk.json": json.dumps({"version": f"{cef}+g8900448+chromium-{chromium}"}),
        "helpers/cef/Cargo.lock": f'[[package]]\nname = "cef"\nversion = "158.1.1+{crate or cef}"\n',
        "helpers/gecko/build.py":
            f'VERSION = "{gecko}"\nR = f"https://archive.mozilla.org/pub/firefox/releases/{{VERSION}}/"\n',
        "helpers/ladybird/pins.json": json.dumps({
            "previous": {"revision": "0" * 40}, "snapshot": {"revision": SNAPSHOT}}),
        "resources/ublock/pin.json": json.dumps({"release": library, "commit": "6e0acf8d" + "0" * 32}),
        "helpers/webkit/build.rs": f'.atleast_version("{webkit}")\n.probe("webkitgtk-6.0")',
        "scripts/windows-ladybird.py":
            f'# https://download.ladybird.org/releases.json\nVERSION = "{ladybird}"\n',
        "scripts/tests/old.py": f'"{addon.format("1.0.0")}"',
        "android/app/build.gradle.kts": f'"org.mozilla.geckoview:geckoview-omni:{view}"',
        "android/app/src/main/Signed.kt": f'"{addon.format(android)}"' if android else "// gone",
    }
    for name, text in files.items():
        path = Path(root) / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)


class Fixture(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)

    def check(self, engine, feeds=None, **pins):
        repository(self.root, **pins)
        return engines.check(engine, engines.Tree(self.root), feeds or Recorded(), PLAN["engines"][engine])


class PasswordPins(Fixture):
    def setUp(self):
        super().setUp()
        self.module = self.root / "helpers/passwords"
        self.module.mkdir(parents=True)
        self.mod = self.module / "go.mod"
        self.sums = self.module / "go.sum"
        self.sdk = "github.com/1password/onepassword-sdk-go"
        pin = PLAN["passwords"]
        self.mod.write_text(f"go {pin['language']}\nrequire (\n\t{self.sdk} {pin['sdk']}\n)\n")
        self.sums.write_text(f"{self.sdk} {pin['sdk']} {pin['checksum']}\n")

    def check_pins(self, go=None):
        engines.check_password_pins(self.root, PLAN["passwords"], go or PLAN["passwords"]["go"])

    def test_pins_match_without_a_feed(self):
        self.check_pins()

    def test_toolchain_and_language_drift(self):
        with self.assertRaises(engines.PinError):
            self.check_pins("go1.1.1")
        self.mod.write_text(self.mod.read_text().replace(PLAN["passwords"]["language"], "1.1"))
        with self.assertRaises(engines.PinError):
            self.check_pins()

    def test_wrong_version_replacement_and_checksum_drift(self):
        for file, text in (
            (self.mod, self.mod.read_text().replace(PLAN["passwords"]["sdk"], "v0.0.1")),
            (self.mod, self.mod.read_text() + f"replace {self.sdk} => ../sdk\n"),
            (self.sums, self.sums.read_text().replace("h1:", "h1:x")),
            (self.sums, self.sums.read_text().replace(" h1:", "/go.mod h1:")),
            (self.sums, self.sums.read_text() * 2),
        ):
            original = file.read_text()
            file.write_text(text)
            with self.subTest(text=text), self.assertRaises(engines.PinError):
                self.check_pins()
            file.write_text(original)


class Versions(unittest.TestCase):
    def test_order(self):
        number = engines.number
        self.assertLess(number("158.0.8127.99"), number("158.0.8127.108"))
        self.assertEqual(number("162"), number("162.0.0"))
        self.assertLess(number("99.0.20220411174855"), number("162.0.20261204170453"))
        for bad in ("1.78.3b5", "", "1..2", "@owner", "153.9.0esr"):
            with self.assertRaises(ValueError):
                number(bad)

    def test_followed_branch(self):
        follow = engines.followed_branch
        for pinned, chrome, builds, branch in (
            ("158.0.1.1", "159.0.1.1", ["156.0.1.1", "158.0.1.1"], 160),
            ("160.0.1.1", "160.0.1.1", ["156.0.1.1"], 160),
            ("160.0.1.1", "163.0.1.1", ["160.0.1.1", "162.0.1.1"], 160),
            ("160.0.1.1", "164.0.1.1", ["160.0.1.1"], 164),
            ("160.0.1.1", "163.0.1.1", ["164.0.1.1"], 164),
            ("156.0.1.1", "158.0.1.1", ["150.0.1.1"], 156),
        ):
            with self.subTest(pinned=pinned, chrome=chrome, builds=builds):
                self.assertEqual(follow(pinned, chrome, builds), branch)
        # Older branches were supported under other rules.
        self.assertFalse(engines.extended(148))

    def test_exploited_bugs_are_named(self):
        cves = engines.exploited_cves
        text = ("High CVE-2026-9 in V8. Google is aware that an exploit for CVE-2026-1 exists in "
                "the wild. We have reports of CVE-2026-2 being exploited in the wild.")
        self.assertEqual(cves(text), {"CVE-2026-1", "CVE-2026-2"})
        self.assertEqual(cves("High CVE-2026-9 in V8."), set())

    def test_early_stable_is_not_stable(self):
        self.assertEqual(engines.chrome_stable(recording("chrome-win64.json")), "159.0.8154.113")

    def test_exploited(self):
        match = engines.EXPLOITED.search
        self.assertTrue(match("Google is aware that an exploit for CVE-2026-1 exists in the wild."))
        self.assertTrue(match("We have had reports of this issue being exploited in the wild."))
        self.assertFalse(match("could exploit heap corruption via a crafted HTML page. In the wild"))


class Pins(Fixture):
    def test_repository(self):
        """The real pins must stay readable."""
        tree = engines.Tree(ROOT)
        pins = engines.chromium_pins(tree, self.any_cef(tree))
        self.assertEqual(len(pins), 2)
        for engine in set(engines.CHECKS) - {"chromium"}:
            result = engines.check(engine, tree, Recorded(), PLAN["engines"][engine])
            self.assertFalse(any("Pin not found" in n for n in result.notes), result.notes)

    @staticmethod
    def any_cef(tree):
        version = json.loads(tree.files["helpers/cef/sdk.json"])["version"]
        cef, _, chromium = version.split("+")
        crate = re.search(r'^name = "cef"\nversion = "[\d.]+\+([\d.]+)"', tree.files["helpers/cef/Cargo.lock"], re.M)
        build = [{"cef_version": f"{v}+g", "channel": "stable", "chromium_version": chromium.split("-")[1]}
                 for v in (cef, crate[1])]
        return {p: {"versions": build} for p in engines.CEF_PLATFORMS}

    def test_lowest_pin_counts(self):
        result = self.check("ublock-library", android="1.78.0")
        self.assertEqual((result.pinned, result.state), ("1.78.0", "routine"))
        self.assertEqual(len(result.pins), 2)

    def test_test_fixtures_are_not_pins(self):
        result = self.check("ublock-library")
        self.assertEqual(result.pinned, "1.78.2")
        self.assertEqual([pin.path for pin in result.pins], ["resources/ublock/pin.json"])

    def test_missing_pin(self):
        repository(self.root)
        (self.root / "helpers/gecko/build.py").write_text("moved")
        (self.root / "helpers/cef/sdk.json").write_text("{}")
        (self.root / "resources/ublock/pin.json").write_text("{}")
        tree = engines.Tree(self.root)
        for engine, label in (("gecko", "Gecko helper"), ("chromium", "CEF downloads"),
                              ("ublock-library", "Scriptlet library")):
            result = engines.check(engine, tree, Recorded(), PLAN["engines"][engine])
            self.assertEqual(result.state, "unknown")
            self.assertIn(label, result.notes[0])


class Classes(Fixture):
    def test_recorded_day(self):
        expected = {
            "chromium": "security", "ublock-library": "current",
            "gecko": "current", "geckoview": "current", "ladybird-windows": "security",
            "webkitgtk": "current", "android-webview": "system", "wkwebview": "system",
        }
        for engine, state in expected.items():
            with self.subTest(engine):
                result = self.check(engine)
                self.assertEqual(result.state, state, result.notes)

    def test_post_paging_counts_received_entries(self):
        asked = []

        class Paged(Recorded):
            def fetch(self, url, tries=3):
                asked.append(int(url.rsplit("=", 1)[1]))
                posts = recording("chrome-posts.json")["feed"]["entry"][asked[-1] - 1:][:2]
                return json.dumps({"feed": {"entry": posts}})

        posts, complete = engines.posts_since(Paged(), "157.0.8103.50")
        self.assertEqual((asked, len(posts), complete), ([1, 3, 5], 5, True))
        self.assertFalse(engines.posts_since(Recorded(), "150.0.1.1")[1])

    def test_gecko(self):
        self.assertEqual(self.check("gecko", gecko="162.0.1").state, "routine")
        result = self.check("gecko", gecko="162")
        self.assertEqual(result.state, "security")
        self.assertIn("mfsa2026-142, high impact", result.links[0][0])
        page = (RECORDED / "mozilla-advisories.html").read_text().replace("level high", "level critical", 1)
        self.assertEqual(self.check("gecko", Recorded(mozilla_advisories_html=page), gecko="162").state, "urgent")
        wild = Recorded(mozilla_advisory_html="<p>We know of this bug being exploited in the wild.</p>")
        self.assertEqual(self.check("gecko", wild, gecko="162").state, "urgent")

    def test_geckoview(self):
        result = self.check("geckoview", view="162.0.20261214154921")
        self.assertEqual(result.state, "routine")
        self.assertIn("Firefox 162.0.1 to 162.0.2", result.notes[0])
        self.assertEqual(self.check("geckoview", view="162.0.20261204170453").state, "security")

    def test_ublock(self):
        self.assertEqual(self.check("ublock-library", library="1.78.0").state, "routine")
        result = self.check("ublock-library", library="1.77.4")
        self.assertEqual((result.state, result.target), ("security", "1.78.2"))
        critical = recording("ublock-security.json")
        critical[0]["severity"] = "critical"
        feeds = Recorded(ublock_security_json=critical)
        self.assertEqual(self.check("ublock-library", feeds, library="1.77.4").state, "urgent")

    def test_ladybird_lab_age(self):
        repository(self.root)
        tree, policy = engines.Tree(self.root), PLAN["engines"]["ladybird-lab"]
        run = lambda *day: engines.ladybird_lab(tree, Recorded(), policy, datetime.date(*day))
        self.assertEqual(run(2027, 1, 28).state, "current")
        late, later = run(2027, 1, 29), run(2027, 3, 1)
        self.assertEqual(late.state, "routine")
        self.assertEqual(late.target, later.target)

    def test_webkitgtk(self):
        self.assertEqual(self.check("webkitgtk", webkit="2.54.5").state, "routine")
        self.assertEqual(self.check("webkitgtk", webkit="2.54.3").state, "security")
        page = (RECORDED / "WSA-2026-0008.html").read_text().replace("2.54.4.", "2.54.4. Exploited in the wild.")
        self.assertEqual(self.check("webkitgtk", Recorded(WSA_2026_0008_html=page), webkit="2.54.3").state, "urgent")

    def test_broken_feeds_are_unknown(self):
        down = engines.FeedError("https://feed.test failed (HTTP 503)")
        for engine, name in (
            ("chromium", "chrome_linux_json"), ("chromium", "chrome_posts_json"),
            ("chromium", "cef_index_json"), ("gecko", "firefox_versions_json"),
            ("geckoview", "geckoview_xml"), ("chromium", "chrome_schedule_json"),
            ("ublock-library", "ublock_releases_json"), ("ladybird-windows", "ladybird_releases_json"),
            ("ladybird-lab", "ladybird_commit_json"), ("webkitgtk", "webkitgtk_releases_html"),
        ):
            for answer in (down, "[]", "{}", "null", "<html>Sorry</html>"):
                with self.subTest(engine=engine, source=name, answer=str(answer)):
                    self.assertEqual(self.check(engine, Recorded(**{name: answer})).state, "unknown")

    def test_changed_advisories_are_unknown(self):
        for engine, name, pin in (
            ("gecko", "mozilla_advisories_html", {"gecko": "162"}),
            ("webkitgtk", "webkitgtk_security_html", {"webkit": "2.54.3"}),
            ("webkitgtk", "WSA_2026_0008_html", {"webkit": "2.54.3"}),
            ("ublock-library", "ublock_security_json", {"library": "1.77.4"}),
        ):
            with self.subTest(name):
                self.assertEqual(self.check(engine, Recorded(**{name: "{}x"}), **pin).state, "unknown")


def post(version, text, number=16):
    return {
        "link": [{"rel": "alternate", "href": f"https://chromereleases.googleblog.com/{version}"}],
        "content": {"$t": f"<p>Updated to {version}.</p><p>This update includes {number} security fixes. {text}</p>"},
    }


class Chromium(Fixture):
    """Follow an extended CEF branch through its life."""

    WILD = "Google is aware that an exploit for CVE-2027-7 exists in the wild."

    def test_the_first_day_names_the_extended_branch(self):
        result = self.check("chromium")
        self.assertEqual((result.state, result.target, result.ready), ("security", "160", "none"))
        notes = " ".join(result.notes)
        self.assertIn("Chrome 159 is not applicable: CEF skips odd milestones. We follow 160.", notes)
        self.assertIn("CEF 160 has no stable build for all platforms yet.", notes)
        self.assertIn("Chrome 160, the next extended branch, is due on 2027-01-05.", notes)
        text = "\n".join(t for t, _ in result.links)
        self.assertIn("159.0.8154.107: 236 security fixes, 22 rated Critical", text)
        self.assertNotIn("158.0.8127", text)

    def scenario(self, pin="160.0.8195.50", chrome="161.0.8220.10", builds=(), posts=(),
                 extended=(), day=(2027, 2, 1), crate="160.0.5"):
        """Chrome, CEF and our pin at some day in the life of CEF 160."""
        index = recording("cef-index.json")
        for cef, version, platforms in (("160.0.5", "160.0.8195.50", engines.CEF_PLATFORMS), *builds):
            for platform in platforms:
                index[platform]["versions"].append({
                    "cef_version": f"{cef}+g1+chromium-{version}", "channel": "stable",
                    "chromium_version": version,
                })
        stable = {"releases": [{"version": chrome, "fraction": 1}]}
        oldest = post("150.0.7871.1", "")
        feeds = Recorded(
            cef_index_json=index,
            chrome_linux_json=stable, chrome_win64_json=stable, chrome_mac_arm64_json=stable,
            chrome_posts_json={"feed": {"entry": [*posts, oldest]}},
            chrome_extended_posts_json={"feed": {"entry": [*extended, oldest]}},
            cef_crate_json={"versions": [{"num": f"160.1.0+{crate}", "yanked": False}]},
        )
        cef = "158.0.7" if pin.startswith("158") else "160.0.5" if pin.endswith(".50") else "160.0.9"
        repository(self.root, chromium=pin, cef=cef)
        return engines.chromium(engines.Tree(self.root), feeds, {}, datetime.date(*day))

    def test_a_stable_build_for_every_platform_becomes_the_target(self):
        old = dict(pin="158.0.8127.108", chrome="160.0.8195.60")
        self.assertEqual(
            (self.scenario(**old).target, self.scenario(**old).ready),
            ("160.0.8195.50", "cef-160.0.5-crate"),
        )
        self.assertEqual(self.scenario(**old, crate="158.0.7").ready, "cef-160.0.5")
        newer = ("160.0.9", "160.0.8195.60")
        partial = self.scenario(**old, builds=[(*newer, ("linux64", "windows64", "macosx64"))])
        self.assertEqual(partial.target, "160.0.8195.50")
        whole = self.scenario(**old, builds=[(*newer, engines.CEF_PLATFORMS)])
        self.assertEqual(whole.target, "160.0.8195.60")

    def test_other_milestones_need_no_update(self):
        for chrome, reason in (("161.0.8220.10", "CEF skips odd"), ("162.0.8240.10", "not an extended")):
            result = self.scenario(
                chrome=chrome, posts=[post(chrome, "Critical CVE-2027-1")],
                builds=[("162.0.3", "162.0.8240.10", engines.CEF_PLATFORMS)],
            )
            with self.subTest(chrome):
                self.assertEqual((result.state, result.target), ("current", "160.0.8195.50"))
                self.assertIn(reason, " ".join(result.notes))
                self.assertEqual([t for t, _ in result.links], ["CEF builds"])

    def test_fixes_on_our_branch_wait_for_cef(self):
        fixes = [post("160.0.8195.60", "High CVE-2027-2")]
        waiting = self.scenario(extended=fixes)
        self.assertEqual(waiting.state, "current")
        self.assertIn("no build with these fixes", " ".join(waiting.notes))
        build = [("160.0.9", "160.0.8195.60", engines.CEF_PLATFORMS)]
        ready = self.scenario(extended=fixes, builds=build)
        self.assertEqual((ready.state, ready.target), ("security", "160.0.8195.60"))
        # Both channels announce the first versions of an extended branch.
        twice = self.scenario(extended=fixes, posts=fixes, builds=build)
        self.assertEqual(len(twice.links), 2)
        self.assertEqual(self.scenario(builds=build).state, "routine")

    def test_an_exploited_bug_stays_urgent_until_our_branch_has_the_fix(self):
        posts = [post("161.0.8220.10", self.WILD)]
        result = self.scenario(posts=posts)
        self.assertEqual((result.state, result.target), ("urgent", "a CEF 160 build with the fix"))
        self.assertIn("Chrome 160 has no fix for it yet", result.links[0][0])
        # An advisory without a number can't be matched, so it stays urgent.
        unnamed = [post("161.0.8220.10", "We know of a bug that is exploited in the wild.")]
        fix = [post("160.0.8195.60", self.WILD)]
        self.assertEqual(self.scenario(posts=unnamed, extended=fix[:0]).state, "urgent")
        result = self.scenario(posts=posts, extended=fix)
        self.assertEqual((result.state, result.target), ("urgent", "160.0.8195.60"))
        self.assertIn("CEF has no build with this fix yet", " ".join(result.notes))
        build = [("160.0.9", "160.0.8195.60", engines.CEF_PLATFORMS)]
        result = self.scenario(posts=posts, extended=fix, builds=build)
        self.assertEqual((result.state, result.ready), ("urgent", "cef-160.0.9"))
        result = self.scenario(pin="160.0.8195.60", posts=posts, extended=fix, builds=build)
        self.assertEqual(result.state, "current", result.notes)

    def test_the_next_extended_branch_is_announced_two_weeks_ahead(self):
        self.assertEqual(self.scenario(day=(2027, 2, 15)).state, "current")
        for day in ((2027, 2, 16), (2027, 3, 3)):
            result = self.scenario(day=day)
            self.assertEqual((result.state, result.target), ("routine", "164"))
            self.assertIn("Prepare the move to CEF 164 now", " ".join(result.notes))
        behind = dict(builds=[("160.0.9", "160.0.8195.60", engines.CEF_PLATFORMS)])
        self.assertEqual(self.scenario(**behind, day=(2027, 2, 15)).ready, "cef-160.0.9")
        result = self.scenario(**behind, day=(2027, 2, 16))
        self.assertEqual((result.target, result.ready), ("160.0.8195.60", "cef-160.0.9, 164 due"))

    def test_the_old_branch_is_behind_when_the_next_one_is_out(self):
        posts = [post("164.0.8300.10", "High CVE-2027-3", 40)]
        schedule = {"mstones": [{"mstone": 168, "stable_date": "2027-04-27T00:00:00"}]}
        original = Recorded.fetch

        def fetch(feeds, url, tries=3):
            return json.dumps(schedule) if url.endswith("=168") else original(feeds, url, tries)

        with patch.object(Recorded, "fetch", fetch):
            result = self.scenario(chrome="164.0.8300.10", posts=posts, day=(2027, 3, 4))
        self.assertEqual((result.state, result.target, result.ready), ("security", "164", "none"))
        self.assertIn("168, the next extended branch, is due on 2027-04-27", " ".join(result.notes))

    def test_the_crate_counts_too(self):
        repository(self.root, chromium="160.0.8195.19", cef="160.1.0", crate="158.0.7")
        result = engines.check("chromium", engines.Tree(self.root), Recorded(), {})
        self.assertEqual(result.pinned, "158.0.8127.108")


class Fetching(unittest.TestCase):
    def setUp(self):
        wait = patch.object(engines.time, "sleep")
        wait.start()
        self.addCleanup(wait.stop)

    def fetch(self, url, *answers):
        seen = []

        def answer(request, timeout):
            seen.append(request.unredirected_hdrs.get("Authorization"))
            value = answers[len(seen) - 1]
            if isinstance(value, int):
                raise urllib.error.HTTPError(url, value, "", {}, io.BytesIO())
            return io.BytesIO(value)

        with patch.object(engines.urllib.request, "urlopen", answer):
            try:
                return engines.Feeds("secret").fetch(url), seen
            except engines.FeedError as error:
                return str(error), seen

    def test_token_stays_with_github(self):
        self.assertEqual(self.fetch("https://feed.test/", b"ok"), ("ok", [None]))
        url = "https://api.github.com/repos/a/b"
        self.assertEqual(self.fetch(url, b"ok"), ("ok", ["Bearer secret"]))
        self.assertEqual(self.fetch(url, 403, b"ok"), ("ok", ["Bearer secret", None]))

    def test_retry(self):
        self.assertEqual(self.fetch("https://feed.test/", 503, b"ok")[0], "ok")
        text, seen = self.fetch("https://feed.test/", 404)
        self.assertIn("HTTP 404", text)
        self.assertEqual(len(seen), 1)
        self.assertEqual(len(self.fetch("https://feed.test/", 503, 503, 503)[1]), 3)


class FakeGitHub(issues.GitHub):
    """Keep issues in memory behind the real request code."""

    def __init__(self, dry_run=False):
        super().__init__("owner/repo", "token", dry_run)
        self.stored, self.comments, self.labels, self.writes = [], [], [{"name": "bug"}], 0

    def call(self, method, path, body=None):
        if method == "GET":
            stored = self.labels if path.startswith("labels") else self.stored
            return copy.deepcopy(stored) if path.endswith("page=1") else []
        if self.dry_run:
            return super().call(method, path, body)
        self.writes += 1
        if path == "labels":
            self.labels.append(body)
        elif path == "issues":
            self.stored.append({
                **body, "number": len(self.stored) + 1, "state": "open",
                "user": {"login": issues.AUTHOR}, "labels": [{"name": n} for n in body["labels"]],
            })
            return self.stored[-1]
        elif path.endswith("/comments"):
            self.comments.append((int(path.split("/")[1]), body["body"]))
        else:
            if "labels" in body:
                body = {**body, "labels": [{"name": n} for n in body["labels"]]}
            self.stored[int(path.split("/")[1]) - 1].update(body)
        return {}


def result(state="security", target="2.0", pinned="1.0", engine="gecko", ready=""):
    return engines.Result(engine, state, [engines.Pin("Pin", "file", pinned)], pinned, target, ready)


class Issues(unittest.TestCase):
    def setUp(self):
        self.api = FakeGitHub()

    def run_with(self, *results):
        before = self.api.writes
        self.log = issues.sync(results, PLAN, self.api, "owner/repo", engines.title, engines.details)
        return self.api.writes - before

    def test_open_then_unchanged(self):
        self.run_with(result())
        issue = self.api.stored[0]
        self.assertEqual(issue["title"], "Engine update: Gecko 1.0 → 2.0 (security)")
        self.assertEqual(issue["assignees"], ["owner"])
        self.assertEqual([l["name"] for l in issue["labels"]], ["engine-update", "security"])
        self.assertIn("python3 helpers/gecko/build.py linux windows macos", issue["body"])
        self.assertIn("gh workflow run checks.yml --repo owner/repo --ref master -f checks=windows", issue["body"])
        self.assertEqual(self.run_with(result()), 0)
        self.assertEqual(self.api.comments, [])

    def test_changes_add_one_comment(self):
        self.run_with(result())
        self.api.stored[0]["labels"].append({"name": "mine"})
        self.run_with(result("urgent", "3.0"))
        self.assertEqual(len(self.api.stored), 1)
        self.assertEqual(self.api.stored[0]["title"], "Engine update: Gecko 1.0 → 3.0 (urgent)")
        self.assertEqual([l["name"] for l in self.api.stored[0]["labels"]], ["engine-update", "mine", "urgent"])
        self.assertEqual(len(self.api.comments), 1)
        self.assertIn("now **3.0** (was 2.0)", self.api.comments[0][1])
        self.assertIn("from security to **urgent**", self.api.comments[0][1])
        self.run_with(result("urgent", "3.0", ready="cef-1"))
        self.assertEqual(len(self.api.comments), 2)
        self.assertEqual(self.run_with(result("urgent", "3.0", ready="cef-1")), 0)

    def test_moved_pin_updates_silently(self):
        self.run_with(result())
        self.assertEqual(self.run_with(result(pinned="1.5")), 1)
        self.assertIn("1.5 → 2.0", self.api.stored[0]["title"])
        self.assertEqual(self.api.comments, [])

    def test_close_and_reopen(self):
        self.run_with(result())
        self.run_with(result("current", pinned="2.0"))
        self.assertEqual(self.api.stored[0]["state"], "closed")
        self.assertIn("up to date with 2.0", self.api.comments[0][1])
        self.assertEqual(self.run_with(result("current", pinned="2.0")), 0)
        # Going back to the old pin is news, even with the same target.
        self.run_with(result())
        self.assertEqual([i["state"] for i in self.api.stored], ["closed", "open"])

    def test_closed_by_hand(self):
        self.run_with(result())
        self.api.stored[0]["state"] = "closed"
        self.assertEqual(self.run_with(result()), 0)
        self.run_with(result(target="3.0"))
        self.assertEqual(len(self.api.stored), 2)

    def test_unknown_leaves_issues_alone(self):
        self.run_with(result())
        self.assertEqual(self.run_with(engines.Result("gecko", "unknown")), 0)
        self.assertEqual(self.api.stored[0]["state"], "open")

    def test_notify_level(self):
        system = [result("routine", engine="webkitgtk"), result("system", engine="wkwebview")]
        self.assertEqual(self.run_with(*system), 0)
        self.run_with(result("security", engine="webkitgtk"))
        self.assertEqual(len(self.api.stored), 1)

    def test_ignores_markers_from_others(self):
        self.run_with(result())
        self.api.stored[0]["user"]["login"] = "stranger"
        self.run_with(result())
        self.assertEqual(len(self.api.stored), 2)

    def test_dry_run_writes_nothing(self):
        self.api = FakeGitHub(dry_run=True)
        self.assertEqual(self.run_with(result()), 0)
        self.assertEqual((self.api.stored, self.api.comments), ([], []))
        self.assertIn("open “Engine update", self.log[0])


class Mapping(unittest.TestCase):
    def test_commands_exist(self):
        """A rebuild step must name scripts and workflows that are still there."""
        for engine, policy in PLAN["engines"].items():
            self.assertIn(policy["notify"], issues.RANK)
            for step in policy["steps"]:
                self.assertIn(step["where"], PLAN["places"])
                for line in step.get("run", []):
                    for path in re.findall(r"(?<![\w$/.-])(?:scripts|helpers|android|resources)/[\w./-]+", line):
                        self.assertTrue((ROOT / path).is_file(), f"{engine}: {path}")
                if "workflow" in step:
                    text = (ROOT / ".github/workflows" / step["workflow"]).read_text()
                    for inputs in step["inputs"]:
                        for name, value in inputs.items():
                            options = text.split(f"      {name}:", 1)[1].split("options: [", 1)[1].split("]")[0]
                            self.assertIn(value, options.split(", "))
            if policy["steps"]:
                self.assertTrue((ROOT / policy["docs"]).is_file())


if __name__ == "__main__":
    unittest.main()
