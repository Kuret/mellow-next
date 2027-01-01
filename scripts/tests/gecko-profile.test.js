"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const { source, spares } = require("./gecko-window.js");

function controller(textureHandshake) {
  const replies = [];
  let launches = 0;
  const receive = vm.runInNewContext(
    source + "\nprofileController(null, null, null, null, spareWindow())",
    {
    ChromeUtils: {
      importESModule: () => ({
        BrowserWindowTracker: {
          openWindow() {
            launches++;
            return { addEventListener() {} };
          },
        },
      }),
    },
    Services: {
      focus: {},
      obs: { addObserver() {} },
      prefs: { setBoolPref() {} },
    },
    socket: { send: (bytes) => replies.push(Buffer.from(bytes)) },
    textureHandshake,
    guardTabs() {},
    web: () => true,
    Cc: { "@mozilla.org/supports-string;1": { createInstance: () => ({}) } },
    Ci: {},
    window: {},
    quit: assert.fail,
    setTimeout: () => 1,
    clearTimeout() {},
    closed: false,
  });
  return { receive, replies, launches: () => launches };
}

test("a profile can report readiness without opening a page", () => {
  for (const textures of [false, true]) {
    const { receive, replies, launches } = controller(textures);
    if (textures) {
      assert.throws(() => receive({ Prepare: 1 }), /negotiation/);
      receive({ SharedTextures: false });
    }
    for (const id of [1, 0x12345678, 0xffffffff]) {
      receive({ Prepare: id });
      const packet = replies.shift();
      assert.equal(packet.length, 8);
      assert.equal(packet.readUInt32LE(0), id);
      assert.equal(packet.toString("ascii", 4), "MLP1");
      assert.equal(launches(), 0);
    }
    for (const id of [-3, 0, 3.5, 0x100000000, "4", null]) {
      assert.throws(() => receive({ Prepare: id }), /Invalid page ID/);
    }
    assert.equal(replies.length, 0);
    assert.equal(launches(), 0);
    receive({ Open: { id: 2, size: {}, url: "https://example.test", shield: true } });
    assert.equal(launches(), 1);
    assert.throws(() => receive({ Prepare: 2 }), /Invalid page ID/);
  }
});

test("one blank window waits for the next tab and serves only that tab", async () => {
  const { spare, opened, tick } = spares();
  const first = await spare.take({});
  assert.equal(opened.length, 1);
  await tick(1000);
  assert.equal(opened.length, 2);
  assert.equal(opened[1].listeners.size, 1);
  const second = await spare.take({});
  assert.equal(second, opened[1]);
  assert.notEqual(first, second);
  // The page's own guard replaces the one for the blank window.
  assert.equal(second.listeners.size, 0);
  assert.equal(opened.length, 2);
});

test("a page waits for the empty document of its new window", async () => {
  const { spare, opened, settle, tick } = spares({ slow: true });
  let child = null;
  spare.take({}).then((window) => (child = window));
  await settle();
  const [window] = opened;
  assert.equal(window.progress.size, 1);
  assert.equal(child, null);
  // A frame, a start or a single request is not the end of the document.
  window.ends(false);
  window.ends(true, 1);
  window.ends(true, 16);
  await settle();
  assert.equal(child, null);
  window.ends();
  await settle();
  assert.equal(child, window);
  assert.equal(window.progress.size, 0);
  // Nothing may keep a page from opening for good.
  spare.take({}).then((window) => (child = window));
  await settle();
  assert.equal(child, window);
  await tick(8000);
  assert.equal(child, opened[1]);
});

test("the blank window leaves the keyboard with the page in use", async () => {
  const { spare, opened, focus, tick } = spares();
  const page = await spare.take({});
  assert.equal(focus.activeWindow, page);
  await tick(1000);
  assert.equal(opened.length, 2);
  assert.equal(focus.activeWindow, page);
  // A page that closed meanwhile can't take it back.
  const next = await spare.take({});
  next.focus();
  next.closed = true;
  await tick(1000);
  assert.equal(focus.activeWindow, opened[2]);
});

test("no window is built while somebody is typing or scrolling", async () => {
  const { spare, opened, tick } = spares();
  await spare.take({});
  for (let i = 0; i < 3; i++) {
    spare.touch();
    await tick(800);
    assert.equal(opened.length, 1);
  }
  await tick(1000);
  assert.equal(opened.length, 2);
});

test("a blank window that something else has used is thrown away", async () => {
  for (const spoil of [
    (child) => child.gBrowser.tabs.push({}),
    (child) => (child.gBrowser.currentURI.spec = "https://example.test/"),
  ]) {
    const { spare, opened, tick } = spares();
    await spare.take({});
    await tick(1000);
    spoil(opened[1]);
    assert.equal(await spare.take({}), opened[2]);
    assert.ok(opened[1].closed);
  }
});
