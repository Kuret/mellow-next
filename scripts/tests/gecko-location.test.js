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
  const flags = { LOCATION_CHANGE_SAME_DOCUMENT: 1 };
  const progress = vm.runInNewContext(section + "\nprogress", {
    browser,
    Ci: { nsIWebProgressListener: flags },
    web: () => true,
    navigation: 0,
    previousTitle: "",
    closed: false,
    muted: false,
    hidden: false,
    input: { cancel() {}, reset() {} },
    media: null,
    icon() {},
    reader: { changed() {} },
    find: { reset() {} },
    view: { wake() {} },
    emit({ Address }) {
      if (Address) events.push(structuredClone(Address));
    },
  });
  async function visit(innerWindowId, path, sendQuery, same = false) {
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
      same ? flags.LOCATION_CHANGE_SAME_DOCUMENT : 0,
    );
  }
  return { visit, events };
}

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
