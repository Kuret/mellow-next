"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const source = fs.readFileSync(
  path.resolve(__dirname, "../../helpers/gecko/host.js"),
  "utf8",
);
const section = source.slice(
  source.indexOf('let current = "";'),
  source.indexOf("gBrowser.addTabsProgressListener(progress)"),
);

function fixture() {
  const events = [];
  const browser = { browsingContext: {} };
  const flags = { LOCATION_CHANGE_SAME_DOCUMENT: 1, LOCATION_CHANGE_RELOAD: 4 };
  let report;
  const order = fs.readFileSync(
    path.resolve(__dirname, "../../helpers/gecko/order.js"),
    "utf8",
  );
  const input = fs.readFileSync(
    path.resolve(__dirname, "../../helpers/gecko/input.js"),
    "utf8",
  );
  const progress = vm.runInNewContext(
    [
      order,
      input,
      "const input = makeInput(view, {}, {}, () => {});",
      section,
      "progress",
    ].join("\n"),
    {
      browser,
      Ci: { nsIWebProgressListener: flags },
      web: () => true,
      navigation: 0,
      previousTitle: "",
      closed: false,
      muted: false,
      hidden: false,
      gBrowser: { selectedBrowser: browser },
      ChromeUtils: {
        importESModule: () => ({
          listenToPage(_, listener) {
            report = listener;
          },
        }),
      },
      window: { setTimeout, clearTimeout },
      performance,
      media: null,
      icon() {},
      reader: { changed() {} },
      find: { reset() {} },
      view: { active: browser, wake() {}, menu: { hide() {} } },
      emit({ Address, SignInField }) {
        if (Address) events.push(structuredClone(Address));
        if (SignInField !== undefined) events.push(SignInField);
      },
    },
  );
  async function visit(innerWindowId, path, sendQuery, same = false, reload = false) {
    // Use a new JS wrapper even when the underlying document is unchanged.
    browser.browsingContext.currentWindowGlobal = {
      innerWindowId,
      getActor: () => ({ sendQuery }),
    };
    browser.currentURI = { spec: "https://example.test/" + path };
    await progress.onLocationChange(
      browser,
      { isTopLevel: true },
      null,
      browser.currentURI,
      (same ? flags.LOCATION_CHANGE_SAME_DOCUMENT : 0) |
        (reload ? flags.LOCATION_CHANGE_RELOAD : 0),
    );
  }
  const focus = (serial) =>
    report(
      browser,
      "SignInField",
      serial,
      browser.browsingContext.currentWindowGlobal,
    );
  return { visit, events, focus };
}

test("a reload preserves a local receipt until a separate navigation", async () => {
  const { visit, events } = fixture();
  await visit(11, "receipt", () => false);
  let observed;
  await visit(
    12, "receipt",
    (name, data) => {
      observed = [name, data.localReload];
      return true;
    },
    false, true,
  );
  assert.deepEqual(observed, ["IsGet", true]);
  await visit(12, "review", () => true, true);
  await visit(13, "next", () => true);
  await visit(14, "next", () => true, false, true);
  assert.deepEqual(events.map((e) => e.share), [false, false, false, true, true]);
});

test("a same-document navigation reuses only its own method decision", async () => {
  const { visit, events } = fixture();
  let requests = 0;
  await visit(11, "home", () => true);
  await visit(11, "later", () => ++requests, true);
  await visit(12, "receipt", () => false, true);
  await visit(12, "private", () => ++requests, true);
  assert.equal(requests, 0);
  assert.deepEqual(
    events.map(({ share, same_document }) => [share, same_document]),
    [
      [true, false],
      [true, true],
      [false, false],
      [false, true],
    ],
  );
});

test("a late method reply cannot change the new document at the same URL", async () => {
  const { visit, events } = fixture();
  let reply;
  const previous = visit(
    11,
    "start",
    () =>
      new Promise((resolve) => {
        reply = resolve;
      }),
  );
  await visit(12, "start", () => false, true);
  reply(true);
  await previous;
  assert.equal(events.length, 1);
  assert.equal(events[0].share, false);
  assert.equal(events[0].same_document, false);
});
test("autofocus is available only after its own address commits", async () => {
  const { visit, events, focus } = fixture();
  await visit(11, "home", () => true);
  focus(1);
  assert.equal(events.at(-1), 1);
  events.length = 0;
  let finish;
  const reload = visit(
    12,
    "home",
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  focus(1);
  assert.deepEqual(events, [null]);
  finish(true);
  await reload;
  assert.equal(events[1].url, "https://example.test/home");
  assert.equal(events[2], 2);
  assert.equal(events.length, 3);
});

test("a blurred or superseded document cannot publish pending autofocus", async () => {
  const { visit, events, focus } = fixture();
  const first = visit(11, "home", () => true);
  focus(1);
  focus(null);
  await first;
  assert.equal(events.length, 1);
  const old = visit(12, "other", () => true);
  focus(2);
  await visit(13, "other", () => true);
  await old;
  assert.equal(events.length, 2);
  assert.equal(events[1].url, "https://example.test/other");
  focus(3);
  assert.equal(events[2], 1);
});
