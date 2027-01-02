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
const match = editsSource.match(
  /const LISTENER: &str = concat!\(\s*r#"([\s\S]*?)"#,\s*include_str!\("([^"]+)"\),\s*r#"([\s\S]*?)"#\s*\);/,
);
assert.ok(match, "failed to extract LISTENER from helpers/cef/src/edits.rs");
const grip = fs.readFileSync(path.resolve(__dirname, "../../helpers/cef/src", match[2]), "utf8");
const listenerSource = match[1] + grip + match[3];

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

test("only empty header space can initiate a window move", () => {
  const gripAt = vm.runInNewContext(grip + "\nmellowWindowGrip");
  const document = { documentElement: { clientWidth: 800, clientHeight: 600 } };
  const win = {
    document, innerWidth: 800, innerHeight: 600,
    getComputedStyle: () => ({ cursor: "auto", userSelect: "auto" }),
    setTimeout: (fn, delay) => { if (!delay) fn(); },
    addEventListener() {},
  };
  win.top = win;
  const header = {
    nodeType: 1, localName: "header", ownerDocument: document, isConnected: true,
    tabIndex: -1, getAttribute: () => null, matches: () => false,
  };
  const e = { button: 0, buttons: 1, detail: 1, clientX: 400, clientY: 30,
    isTrusted: true, composedPath: () => [header] };
  const reports = [];
  function press(change) {
    gripAt({ ...e, ...change }, win, (...args) => reports.push(args));
  }
  for (const change of [{ isTrusted: false }, { ctrlKey: true }, { clientY: 97 },
    { button: 1 }, { detail: 2 }, { defaultPrevented: true }]) press(change);
  for (const control of [{ draggable: true }, { isContentEditable: true }, { tabIndex: 0 },
    { getAttribute: () => "link" }, { matches: () => true }]) {
    press({ composedPath: () => [header, { ...header, ...control }] });
  }
  const role = name => ({...header, getAttribute: () => name});
  const bar = {...role("menubar"), localName: "menu"};
  const wrapper = {...header, localName: "site-menu"};
  const nav = {...header, localName: "nav"};
  for (const route of [
    [role("menuitem"), bar, wrapper, nav],
    [{...header, localName: "span"}, bar, wrapper, nav],
    [{...bar, tabIndex: 0}, wrapper, nav],
    [bar, {...wrapper, onpointerdown() {}}, nav],
    [bar, {...wrapper, shadowRoot: {}}, nav],
    [wrapper, nav],
    [bar, wrapper],
  ]) press({composedPath: () => route});
  const anchor = {...header, localName: "a", textContent: "News", href: "/news",
    draggable: true, tabIndex: 0, getAttribute: () => "menuitem"};
  document.createRange = () => ({selectNodeContents() {},
    getClientRects: () => [{ top: 16, bottom: 40 }]});
  for (const [a, clientY] of [[anchor, 30], [{...anchor, childElementCount: 1}, 5],
    [{...anchor, matches: () => true}, 5], [{...anchor, onclick() {}}, 5]]) {
    press({clientY, composedPath: () => [a, bar, wrapper, nav]});
  }
  press({clientY: 5, composedPath: () => [anchor]});
  assert.deepEqual(reports, []);
  press({clientY: 5, composedPath: () => [anchor, bar, wrapper, nav]});
  press({clientY: 84});
  assert.deepEqual(reports.splice(0), [[5000, 83], [5000, 1400]]);
  press({composedPath: () => [bar, wrapper, nav]});
  press({});
  document.caretPositionFromPoint = () => ({ offsetNode: { nodeType: 3, length: 5 }, offset: 2 });
  document.createRange = () => ({ setStart() {}, setEnd() {},
    getClientRects: () => [{ left: 398, right: 406, top: 20, bottom: 40 }] });
  press({});
  assert.deepEqual(reports, [[5000, 500], [5000, 500]]);
});
