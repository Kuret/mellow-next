"""Validate release results produced by Gradle, GitHub Actions or a device lab."""

import argparse
import hashlib
import json
import subprocess as sp
import xml.etree.ElementTree as ET
from pathlib import Path


def android():
    sp.run(["android/gradlew", "--no-daemon", "-p", "android", ":app:testDebugUnitTest",
            "--rerun"], check=True)
    total = discovered = 0
    for report in Path("android/app/build/test-results/testDebugUnitTest").glob("TEST-*.xml"):
        root = ET.parse(report).getroot()
        if int(root.attrib["failures"]) or int(root.attrib["errors"]):
            raise ValueError(report)
        discovered += int(root.attrib["tests"])
        total += int(root.attrib["tests"]) - int(root.attrib["skipped"])
    print("Android tests:", total, "of", discovered)


def hosted(commit):
    fields = "workflowName,headSha,conclusion,event,url,jobs"
    repo = ["--repo", "Kuret/mellow-next"]
    runs = json.loads(sp.check_output([
        "gh", "run", "list", *repo, "--workflow", "checks.yml", "--commit", commit,
        "--event", "workflow_dispatch", "--json", "databaseId",
    ]))
    for item in runs:
        result = json.loads(sp.check_output([
            "gh", "run", "view", str(item["databaseId"]), *repo, "--json", fields,
        ]))
        if result["headSha"] != commit or result["conclusion"] != "success":
            continue
        jobs = [job for job in result["jobs"] if job["conclusion"] == "success"]
        names = {job["name"] for job in jobs}
        required = {"Android JVM tests", "Check shared Rust core", "Mac desktop",
                    "Windows desktop", "Ladybird on Windows"}
        if required <= names and any(
            step["name"] == "Repeat the WebKit test" and step["conclusion"] == "success"
            for job in jobs for step in job["steps"]
        ):
            print("Hosted checks passed", result["url"])
            return
    raise RuntimeError("Run Check Mellow with all checks on this commit.")


def external(path, commit, artifacts, tests):
    report = json.loads(path.read_text())
    if report["commit"] != commit:
        raise ValueError("Evidence belongs to another commit")
    for artifact in artifacts:
        with artifact.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        if report["sha256"][artifact.name] != digest:
            raise ValueError(f"Evidence belongs to a different {artifact.name}")
    for name in tests:
        proof = report["passed"][name]
        if not isinstance(proof, str) or not proof.strip():
            raise ValueError(f"Missing evidence for {name}")
        print("Verified", name, proof)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kind", choices=["android", "hosted", "external"])
    parser.add_argument("--commit")
    parser.add_argument("--report", type=Path)
    parser.add_argument("--artifacts", nargs="+", type=Path)
    parser.add_argument("--tests", nargs="+")
    args = parser.parse_args()
    if args.kind == "android":
        android()
    elif args.kind == "hosted":
        hosted(args.commit)
    else:
        external(args.report, args.commit, args.artifacts, args.tests)
