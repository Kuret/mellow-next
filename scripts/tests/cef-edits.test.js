"use strict";
const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const editsSource = fs.readFileSync(
  path.resolve(__dirname, "../../helpers/cef/src/edits.rs"),
  "utf8",
);
const match = editsSource.match(/const LISTENER: &str = r#"\(([\s\S]*?)\)"#;/);
assert.ok(match, "failed to extract LISTENER from helpers/cef/src/edits.rs");
const listenerSource = `(${match[1]})`;

function mount() {
  const listeners = new Map();
  const calls = [];
  class FakeMessageChannel {
    constructor() {
      this.port1 = { onmessage: null };
      this.port2 = {
        postMessage: (data) => {
          queueMicrotask(() => this.port1.onmessage?.({ data }));
        },
      };
    }
  }
  const install = vm.runInNewContext(listenerSource, {
    addEventListener(type, fn, capture) {
      assert.equal(capture, true);
      listeners.set(type, fn);
    },
    MessageChannel: FakeMessageChannel,
  });
  install((...args) => calls.push(args.length));
  return {
    calls,
    fire(type, event) {
      const fn = listeners.get(type);
      assert.ok(fn, `missing listener for ${type}`);
      fn(event);
    },
  };
}

test("edited BFCache document re-emits restored edit once per persisted pageshow", () => {
  const page = mount();
  page.fire("input", { isTrusted: false });
  page.fire("pageshow", { isTrusted: true, persisted: true });
  assert.deepEqual(page.calls, []);

  page.fire("input", { isTrusted: true });
  page.fire("change", { isTrusted: true });
  assert.deepEqual(page.calls, [0]);

  // Untrusted and non-persisted pageshow must not emit restored edits.
  page.fire("pageshow", { isTrusted: false, persisted: true });
  page.fire("pageshow", { isTrusted: true, persisted: false });
  assert.deepEqual(page.calls, [0]);

  // Persisted BFCache restore emits one restored notification, and
  // subsequent edits in the same restored document do not repeat it.
  page.fire("pageshow", { isTrusted: true, persisted: true });
  page.fire("input", { isTrusted: true });
  assert.deepEqual(page.calls, [0, 0]);

  // A second BFCache round-trip re-emits once again.
  page.fire("pageshow", { isTrusted: true, persisted: true });
  assert.deepEqual(page.calls, [0, 0, 0]);
});

test("unedited BFCache document stays clean until a trusted edit happens", () => {
  const page = mount();
  page.fire("pageshow", { isTrusted: true, persisted: true });
  assert.deepEqual(page.calls, []);

  page.fire("change", { isTrusted: true });
  page.fire("input", { isTrusted: true });
  assert.deepEqual(page.calls, [0]);
});
