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
      "const input = makeInput(view, {}, () => {});",
      section,
      "progress",
    ].join("\n"),
    {
      browser,
      protection: { committed() {} },
      Ci: { nsIWebProgressListener: flags },
      web: () => true,
      navigation: 0,
      previousTitle: "",
      comparable: false,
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
      emit(message) {
        if (message === "Edited") events.push(message);
        const { Address, SignInField } = message;
        if (Address) events.push(structuredClone(Address));
        if (SignInField !== undefined) events.push(SignInField);
      },
    },
  );
  async function visit(
    innerWindowId, path, sendQuery, same = false, reload = false, entry = innerWindowId,
  ) {
    browser.browsingContext.activeSessionHistoryEntry = {
      navigationId: entry == null ? null : "visit-" + entry,
    };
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
  const edit = (id, flags = {}) =>
    report(browser, "Edited", null, {
      topWindowContext: { innerWindowId: id },
      isCurrentGlobal: true,
      isActiveInTab: true,
      ...flags,
    });
  return { visit, events, focus, edit, context: browser.browsingContext };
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

test("Back knows a local visit even when its document was reloaded and replaced", async () => {
  const { visit, events } = fixture();
  const get = () => true;
  await visit(11, "receipt", () => false);
  await visit(12, "receipt", get, false, true);
  await visit(12, "review", get, true, false, 13);
  await visit(14, "next", get);
  await visit(15, "review", get);
  await visit(16, "next", get, false, false, 14);
  await visit(17, "review", get, false, false, 13);
  await visit(17, "correction", get, true, false, 18);
  await visit(19, "next", get, false, false, 14);
  await visit(20, "review", get, false, false, 15);
  assert.deepEqual(events.map((e) => e.share),
    [false, false, false, true, true, true, false, false, true, true]);
});

test("retiring old visits keeps every local ID still in history", async () => {
  const { visit, events, context } = fixture();
  for (let id = 1; id <= 128; id++) await visit(id, "review", () => false);
  context.sessionHistory = {
    count: 2,
    getEntryAtIndex: (i) => ({ navigationId: ["visit-42", "visit-129"][i] }),
  };
  await visit(129, "review", () => false);
  await visit(130, "review", () => true);
  await visit(131, "review", () => true, false, false, 42);
  await visit(132, "review", () => true, false, false, 129);
  assert.deepEqual(events.slice(-3).map((e) => e.share), [true, false, false]);
});

test("missing history identities cannot promote an untracked receipt", async () => {
  const { visit, events } = fixture();
  await visit(1, "review", () => false, false, false, null);
  await visit(2, "review", () => true);
  assert.deepEqual(events.map((e) => e.share), [false, false]);
});

test("uncertain history trimming keeps the tab local", async () => {
  for (const history of [
    null,
    { count: 130 },
    { count: 1, getEntryAtIndex: () => { throw Error("not available"); } },
    { count: 1, getEntryAtIndex: () => ({ navigationId: "visit-22" }) },
  ]) {
    const { visit, events, context } = fixture();
    context.sessionHistory = history;
    for (let i = 1; i <= 129; i++) await visit(i, "review", () => false);
    await visit(130, "review", () => true);
    assert.equal(events.at(-1).share, false);
  }
});

test("Back cannot borrow a later GET when the original document left before verification", async () => {
  const { visit, events } = fixture();
  let resolve;
  const first = visit(11, "review", () => new Promise((reply) => { resolve = reply; }));
  await visit(12, "link", () => true);
  await visit(13, "review", () => true, false, false, 11);
  resolve(false);
  await first;
  await visit(14, "review", () => true);
  assert.deepEqual(events.map((e) => e.share), [true, false, true]);
});

test("repeated observations of one pending document can still confirm a GET", async () => {
  const { visit, events } = fixture();
  let resolve;
  const first = visit(11, "link", () => new Promise((reply) => { resolve = reply; }));
  await visit(11, "link", () => true);
  resolve(true);
  await first;
  assert.deepEqual(events.map((e) => e.share), [true]);
});

test("Back reasserts edits only for the restored document, after its address", async () => {
  const { visit, edit, events } = fixture();
  await visit(11, "form", () => true);
  edit(11);
  await visit(12, "form", () => true);
  edit(11);
  edit(12, { isActiveInTab: false });
  edit(12, { isCurrentGlobal: false });
  await visit(11, "form", () => true);
  await visit(11, "review", () => true, true);
  assert.deepEqual(events.map(e => e.share ?? e), [true, "Edited", true, true, "Edited", true]);
});

test("input during a method check waits for the correct commit without promoting a receipt", async () => {
  const { visit, edit, events } = fixture();
  let resolve;
  const pending = visit(11, "receipt", () => new Promise(reply => { resolve = reply; }));
  edit(11);
  assert.deepEqual(events, []);
  resolve(false);
  await pending;
  await visit(12, "next", () => true);
  await visit(11, "receipt", () => true);
  assert.deepEqual(events.map(e => e.share ?? e), [false, "Edited", true, false, "Edited"]);
});
