"use strict";
const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

function source(file, pattern) {
  return fs.readFileSync(path.resolve(__dirname, "../..", file), "utf8").match(pattern)[1];
}

const mac = source(
  "crates/desktop/src/page/webkit/navigation/observer.rs",
  /const WATCH: &str = r#"([\s\S]*?)"#;/,
);
const ios = source("ios/MellowNext/WebSurface.swift", /static let observer = """([\s\S]*?)"""/);

function mount(script) {
  const events = {};
  const sent = [];
  const window = {
    addEventListener(name, fn) { events[name] = fn; },
    webkit: {
      messageHandlers: {
        mellowEdited: { postMessage: value => sent.push(value) },
        edited: { postMessage: value => sent.push(value) },
      },
    },
  };
  vm.runInNewContext(script, { window, document: window });
  return { events, sent };
}

for (const [platform, script, flag] of [["macOS", mac, 1], ["iOS", ios, true]]) {
  test(platform + " reports a draft again only when its document is restored", () => {
    const { events, sent } = mount(script);
    const restore = { isTrusted: true, persisted: true };
    events.input({ isTrusted: false });
    events.pageshow(restore);
    assert.deepEqual(sent, []);

    const typed = { isTrusted: true, data: "sample" };
    events.beforeinput?.(typed);
    events.input(typed);
    events.change(typed);
    events.pageshow({ isTrusted: false, persisted: true });
    events.pageshow({ isTrusted: true, persisted: false });
    assert.deepEqual(sent, [flag]);

    events.pageshow(restore);
    events.pageshow(restore);
    assert.deepEqual(sent, [flag, flag, flag]);

    const fresh = mount(script);
    fresh.events.pageshow(restore);
    assert.deepEqual(fresh.sent, []);
  });
}
