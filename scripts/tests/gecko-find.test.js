"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");
const source = fs.readFileSync(
  path.resolve(__dirname, "../../helpers/gecko/document.js"),
  "utf8",
);

function setup() {
  const calls = [];
  const matches = [];
  const timers = new Set();
  const listeners = new Set();
  const finder = {
    addResultListener: (l) => listeners.add(l),
    removeResultListener: (l) => listeners.delete(l),
    removeSelection() {},
    onFindbarOpen() {},
    onFindbarClose() {},
    fastFind: (text) => calls.push(text),
    findAgain: (text, back) => calls.push((back ? "-" : "+") + text),
  };
  const make = vm.runInNewContext(source + "\nfindInPage", {
    browser: { finder, focus() {} },
    closed: false,
    setTimeout: (callback) => {
      timers.add(callback);
      return callback;
    },
    clearTimeout: (id) => timers.delete(id),
    emit: ({ Matches: { index } }) => matches.push(index),
  });
  const submit = make({ wake() {} });
  return {
    calls,
    matches,
    timers,
    listeners,
    type: (text) => submit({ text, next: false, forward: true }),
    step: (text, forward = true) => submit({ text, next: true, forward }),
    reset: submit.reset,
    found(searchString) {
      for (const l of listeners) l.onFindResult({ searchString });
    },
    count(searchString, current) {
      for (const l of listeners) {
        l.onMatchesCountResult({ searchString, current, total: 3 });
      }
    },
  };
}

test("a new edit supersedes pending steps while preserving later Return presses", () => {
  const s = setup();
  s.type("la");
  s.step("la");
  s.type("lak");
  s.type("lake");
  s.step("lake", false);
  s.step("lake");
  assert.deepEqual(s.calls, ["la"]);
  s.found("la");
  s.count("la", 1);
  assert.deepEqual(s.calls, ["la", "lake"]);
  s.found("lake");
  assert.deepEqual(s.matches, []);
  s.count("lake", 1);
  assert.deepEqual(s.calls, ["la", "lake", "-lake"]);
  s.found("lake");
  s.count("lake", 3);
  assert.deepEqual(s.calls, ["la", "lake", "-lake", "+lake"]);
  s.found("lake");
  s.count("lake", 1);
  assert.deepEqual(s.matches, [1, 3, 1]);
  assert.equal(s.timers.size, 0);
});

test("clearing a search or changing documents retires its outstanding replies", () => {
  for (const reset of [(s) => s.type(""), (s) => s.reset()]) {
    const s = setup();
    s.type("lake");
    s.found("lake");
    s.step("lake");
    reset(s);
    assert.equal(s.listeners.size, 0);
    assert.equal(s.timers.size, 0);
    s.type("lake");
    s.count("lake", 2);
    s.found("lake");
    s.count("lake", 1);
    assert.deepEqual(s.calls, ["lake", "lake"]);
    assert.deepEqual(s.matches, [1]);
  }
});

test("a discarded frame cannot block the next search indefinitely", () => {
  const s = setup();
  s.type("lake");
  s.type("ridge");
  const [expire] = s.timers;
  expire();
  s.found("lake");
  s.count("lake", 1);
  s.found("ridge");
  s.count("ridge", 2);
  assert.deepEqual(s.calls, ["lake", "ridge"]);
  assert.deepEqual(s.matches, [2]);
  assert.equal(s.timers.size, 0);
});
