"use strict";
const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const editsSource = fs.readFileSync(
  path.resolve(
    __dirname,
    "../../android/app/src/main/java/app/mellownext/lab/ChromiumEdits.kt",
  ),
  "utf8",
);
const match = editsSource.match(/const val SCRIPT\s*=\s*"""([\s\S]*?)"""/);
assert.ok(match, "failed to extract SCRIPT from ChromiumEdits.kt");
const scriptSource = match[1];

function mount({ throwOnPost = false } = {}) {
  const listeners = new Map();
  const sent = [];
  const window = {
    addEventListener(type, fn, capture) {
      assert.equal(capture, true, `expected capture=true for ${type}`);
      listeners.set(type, fn);
    },
  };
  const mellowEdits = {
    postMessage(value) {
      if (throwOnPost) throw new Error("detached");
      sent.push(value);
    },
  };
  vm.runInNewContext(scriptSource, { window, mellowEdits });
  return {
    sent,
    fire(type, event) {
      const fn = listeners.get(type);
      assert.ok(fn, `missing listener for ${type}`);
      fn(event);
    },
  };
}

test("ignores untrusted events and sends only constant edit signal with no content", () => {
  const page = mount();
  page.fire("input", { isTrusted: false, data: "secret", target: { value: "secret" } });
  page.fire("change", { isTrusted: false, target: { value: "secret" } });
  page.fire("pageshow", { isTrusted: false, persisted: true });
  page.fire("pageshow", { isTrusted: true, persisted: false });
  page.fire("pageshow", { isTrusted: true, persisted: true });
  assert.deepEqual(page.sent, []);

  page.fire("change", { isTrusted: true, target: { value: "checked", type: "checkbox" } });
  page.fire("input", { isTrusted: true, data: "pasted text" });
  page.fire("change", { isTrusted: true, target: { value: "option-2" } });
  assert.deepEqual(page.sent, ["1"]);
});

test("unedited BFCache restore stays clean and detects further trusted edits", () => {
  const page = mount();
  page.fire("pagehide", { isTrusted: true, persisted: true });
  page.fire("pageshow", { isTrusted: true, persisted: true });
  assert.deepEqual(page.sent, []);

  page.fire("input", { isTrusted: false });
  assert.deepEqual(page.sent, []);

  page.fire("input", { isTrusted: true, inputType: "insertFromPaste" });
  page.fire("change", { isTrusted: true });
  assert.deepEqual(page.sent, ["1"]);
});

test("edited BFCache restore re-emits once and keeps detecting further edits", () => {
  const page = mount();
  page.fire("input", { isTrusted: true });
  page.fire("input", { isTrusted: true });
  assert.deepEqual(page.sent, ["1"]);

  // Untrusted pagehide cannot reset deduplication.
  page.fire("pagehide", { isTrusted: false, persisted: true });
  page.fire("input", { isTrusted: true });
  assert.deepEqual(page.sent, ["1"]);

  // Persisted restore re-emits once for the existing draft.
  page.fire("pagehide", { isTrusted: true, persisted: true });
  page.fire("pageshow", { isTrusted: false, persisted: true });
  page.fire("pageshow", { isTrusted: true, persisted: false });
  assert.deepEqual(page.sent, ["1"]);

  page.fire("pageshow", { isTrusted: true, persisted: true });
  assert.deepEqual(page.sent, ["1", "1"]);

  // A further trusted edit on the restored page is still detected once.
  page.fire("change", { isTrusted: true });
  page.fire("input", { isTrusted: true });
  assert.deepEqual(page.sent, ["1", "1", "1"]);

  // A second BFCache round-trip re-emits once again.
  page.fire("pagehide", { isTrusted: true, persisted: true });
  page.fire("pageshow", { isTrusted: true, persisted: true });
  assert.deepEqual(page.sent, ["1", "1", "1", "1"]);
});

test("swallows postMessage errors if WebView bridge is tearing down", () => {
  const page = mount({ throwOnPost: true });
  assert.doesNotThrow(() => {
    page.fire("input", { isTrusted: true });
    page.fire("pageshow", { isTrusted: true, persisted: true });
  });
});
