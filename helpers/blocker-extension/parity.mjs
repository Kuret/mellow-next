// Run from any directory after building the release fixture and Wasm library.
// Arguments are the corpus pages directory and one or more list files.
import {
  readFileSync,
  readdirSync,
  writeFileSync,
  mkdtempSync,
  rmSync,
} from "node:fs";
import { gunzipSync } from "node:zlib";
import { spawnSync } from "node:child_process";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";
import assert from "node:assert/strict";
import { engine } from "./extension/engine.mjs";

const here = fileURLToPath(new URL(".", import.meta.url));
const root = resolve(here, "../..");
const library = join(root, "resources/ublock/library.json");
const [pages = join(root, "crates/host/tests/corpus/pages"), ...lists] =
  process.argv.slice(2);
const queries = [];
let recorded = 0;
for (const name of readdirSync(pages, { withFileTypes: true })
  .filter((d) => d.isDirectory())
  .map((d) => d.name)
  .sort()) {
  const page = JSON.parse(readFileSync(join(pages, name, "requests.json")));
  assert.equal(page.format, 1);
  if (page.recorded) recorded += page.requests.length;
  for (const [i, r] of page.requests.entries()) {
    const kind =
      r.kind === "websocket"
        ? "WebSocket"
        : r.kind[0].toUpperCase() + r.kind.slice(1);
    queries.push({
      kind,
      url: r.url,
      source: i === 0 ? "" : (r.source ?? page.top),
      top: page.top,
      method: r.method ?? "GET",
    });
  }
}
assert.ok(queries.length);
const count = queries.length;
while (queries.length < 1000) queries.push(queries[queries.length % count]);
const work = mkdtempSync(
  join(process.env.TMPDIR || "/var/tmp", "gecko-parity-"),
);
const file = join(work, "queries");
const args = lists[0] === "--defaults" ? lists.splice(0, 2) : [];
const input = lists.length
  ? lists
      .map((path) =>
        path.endsWith(".gz")
          ? gunzipSync(readFileSync(path))
          : readFileSync(path),
      )
      .join("\n")
  : "||doubleclick.net^\n||google-analytics.com^\n||googletagmanager.com^\n/tracker.js$script\n";
try {
  writeFileSync(file, queries.map((q) => JSON.stringify(q)).join("\n"));
  const {
    status,
    stderr,
    stdout: bytes,
  } = spawnSync(
    join(here, "target/release/fixture"),
    [...args, library, file],
    {
      input,
      maxBuffer: 128 * 1024 * 1024,
    },
  );
  assert.equal(status, 0, stderr.toString().slice(-800));
  const native = stderr
    .toString()
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line));
  assert.equal(native.length, queries.length);
  const base = createHash("sha256").update(bytes).digest("hex");
  const overlay = { enabled: true, sites: [], rules: "", trusted: false };
  const wasm = readFileSync(
    join(
      here,
      "target/wasm32-unknown-unknown/release/mellow_gecko_blocker.wasm",
    ),
  );
  const lib = readFileSync(library);
  const start = performance.now();
  const core = await engine(wasm, lib);
  const open = performance.now();
  const policy = await core.policy({ base, overlay }, () => bytes);
  const installed = performance.now();
  const times = [];
  for (const [i, query] of queries.entries()) {
    const before = performance.now();
    const verdict = policy.check(query);
    times.push((performance.now() - before) * 1000);
    assert.deepEqual(verdict, native[i], JSON.stringify(query));
  }
  times.sort((a, b) => a - b);
  const blocked = native.filter((v) => v !== "Allow").length;
  assert.ok(
    blocked > 0 && blocked < native.length,
    "exercise both rules and exceptions",
  );
  console.log({
    count,
    recorded,
    checked: queries.length,
    blocked,
    baseBytes: bytes.length,
    linearBytes: core.bytes,
    wasmMs: open - start,
    policyMs: installed - open,
    medianUs: times[Math.floor(times.length * 0.5)],
    p99Us: times[Math.floor(times.length * 0.99)],
  });
  const bad = Buffer.from(bytes);
  bad[0] ^= 1;
  await assert.rejects(engine(wasm, Buffer.concat([lib, Buffer.from(" ")])));
  const next = await engine(wasm, lib);
  await assert.rejects(next.policy({ base, overlay }, () => bad));
} finally {
  rmSync(work, { recursive: true });
}
