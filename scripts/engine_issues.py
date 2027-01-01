"""Keep one GitHub issue per engine that is behind.

A hidden marker in the body records what the issue last announced. GitHub
notifies people about comments and assignments, never about edits, so a run
that finds the same state leaves the issue alone.
"""

import json
import re
import urllib.request

LABEL = "engine-update"
CLASSES = {
    "routine": ("0e8a16", "A newer engine version is available"),
    "security": ("d93f0b", "The newer engine version fixes security issues"),
    "urgent": ("b60205", "A fixed engine bug is exploited or critical"),
}
RANK = {"routine": 1, "security": 2, "urgent": 3, "never": 4}
# Anyone can open an issue that contains a marker. Trust only our own.
AUTHOR = "github-actions[bot]"
MARKER = re.compile(r"<!-- engine-update (\{.*?\}) -->")


class GitHub:
    def __init__(self, repository, token, dry_run=False):
        self.repository = repository
        self.token = token
        self.dry_run = dry_run

    def call(self, method, path, body=None):
        if self.dry_run and method != "GET":
            return {"number": 0}
        request = urllib.request.Request(
            f"https://api.github.com/repos/{self.repository}/{path}",
            method=method,
            data=None if body is None else json.dumps(body).encode(),
            headers={"Accept": "application/vnd.github+json", "User-Agent": "engine-updates"},
        )
        if self.token:
            request.add_unredirected_header("Authorization", f"Bearer {self.token}")
        with urllib.request.urlopen(request, timeout=30) as response:
            return json.load(response)

    def pages(self, path):
        page = 1
        while items := self.call("GET", f"{path}{'&' if '?' in path else '?'}per_page=100&page={page}"):
            yield from items
            page += 1

    def issues(self):
        return [
            i for i in self.pages(f"issues?state=all&labels={LABEL}")
            if i["user"]["login"] == AUTHOR and "pull_request" not in i
        ]

    def ensure_labels(self):
        present = {label["name"] for label in self.pages("labels")}
        wanted = {LABEL: ("1d76db", "Opened by the daily engine check"), **CLASSES}
        for name, (color, about) in wanted.items():
            if name not in present:
                self.call("POST", "labels", {"name": name, "color": color, "description": about})

    def create(self, **fields):
        return self.call("POST", "issues", fields)["number"]

    def update(self, number, **fields):
        self.call("PATCH", f"issues/{number}", fields)

    def comment(self, number, text):
        self.call("POST", f"issues/{number}/comments", {"body": text})


def state_of(result):
    return {
        "engine": result.engine, "target": result.target,
        "class": result.state, "ready": result.ready,
    }


def mark(state, text):
    return f"<!-- engine-update {json.dumps(state)} -->\n{text}"


def read(issue):
    found = MARKER.search(issue["body"] or "")
    try:
        state = json.loads(found[1]) if found else None
    except ValueError:
        return None
    return state if isinstance(state, dict) and "engine" in state else None


def changes(old, new):
    lines = []
    if old.get("target") != new["target"]:
        lines.append(f"The newest version is now **{new['target']}** (was {old.get('target')}).")
    if old.get("class") != new["class"]:
        lines.append(f"The class changed from {old.get('class')} to **{new['class']}**.")
    if old.get("ready") != new["ready"]:
        lines.append("What CEF offers for this update has changed. The description above has the details.")
    return "\n".join(lines)


def sync(results, plan, api, repository, title, details):
    """Bring the issues in line with the results. Return what was done."""
    tracked = {}
    for issue in sorted(api.issues() if api else [], key=lambda i: i["number"]):
        state = read(issue)
        # Prefer an open issue. Otherwise remember the newest closed one.
        if state and tracked.get(state["engine"], (None, {"state": "closed"}))[1]["state"] != "open":
            tracked[state["engine"]] = state, issue
    log, labels_ready = [], False
    for result in results:
        policy = plan["engines"][result.engine]
        name = policy["name"]
        old, issue = tracked.get(result.engine, (None, None))
        is_open = issue is not None and issue["state"] == "open"
        if result.state == "unknown":
            log.append(f"- {name}: unknown, issues left alone")
            continue
        new = state_of(result)
        if RANK.get(result.state, 0) < RANK[policy["notify"]]:
            if is_open:
                text = (
                    f"The repository is up to date with {result.pinned}."
                    if result.state in ("current", "system")
                    else f"Updates of class {result.state} no longer open an issue for this engine."
                )
                api.comment(issue["number"], text)
                # Forget the target. If it ever applies again, that is news.
                body = MARKER.sub(lambda _: mark({**new, "target": ""}, "").strip(), issue["body"], count=1)
                api.update(issue["number"], state="closed", body=body)
                log.append(f"- {name}: close #{issue['number']}")
            else:
                log.append(f"- {name}: {result.state}, no issue needed")
            continue
        heading = title(result, policy)
        if old == new and is_open and issue["title"] != heading:
            # Our pin moved but is still behind. An edit notifies nobody.
            body = mark(new, details(result, policy, plan["places"], repository))
            api.update(issue["number"], title=heading, body=body)
            log.append(f"- {name}: refresh #{issue['number']} without a comment")
            continue
        if old == new:
            # A closed issue with the same marker was closed by a person.
            log.append(f"- {name}: #{issue['number']} " + ("is unchanged" if is_open else "was closed by hand, left closed"))
            continue
        body = mark(new, details(result, policy, plan["places"], repository))
        if api and not labels_ready:
            api.ensure_labels()
            labels_ready = True
        if is_open:
            # Comment first. If the update then fails, the next run repeats
            # the comment, which beats losing it.
            if text := changes(old, new):
                api.comment(issue["number"], text)
            kept = [l["name"] for l in issue["labels"] if l["name"] not in CLASSES]
            api.update(issue["number"], title=heading, body=body, labels=[*kept, result.state])
            log.append(f"- {name}: update #{issue['number']} to “{heading}”")
        else:
            if api:
                api.create(
                    title=heading, body=body, labels=[LABEL, result.state],
                    assignees=[repository.split("/")[0]],
                )
            log.append(f"- {name}: open “{heading}”")
    return log
