"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

function source(file) {
  return fs.readFileSync(
    path.resolve(__dirname, "../../helpers/gecko", file),
    "utf8",
  );
}

function harness() {
  let page = {};
  let clock = 0;
  let interrupts = 0;
  const timers = new Map();
  const window = {
    setTimeout(fn, delay) {
      timers.set(fn, clock + delay);
      return fn;
    },
    clearTimeout(id) {
      timers.delete(id);
    },
  };
  const make = vm.runInNewContext(source("order.js") + "\norderedInput", {
    performance: { now: () => clock },
    window,
  });
  const sent = [];
  const replies = [];
  const order = make(
    () => page,
    (action) => {
      sent.push(action);
      if (action.Motion) return;
      return new Promise((resolve) => replies.push(resolve));
    },
    () => interrupts++,
  );
  return {
    ...order,
    sent,
    interrupts: () => interrupts,
    timers: () => timers.size,
    replace: () => (page = {}),
    tick(ms) {
      clock += ms;
      for (const [fn, time] of timers) if (time <= clock) fn();
    },
    async ack(ok = true) {
      replies.shift()(ok);
      await Promise.resolve();
    },
  };
}

const down = { Click: { down: true } };
const up = { Click: { down: false } };
const key = { Text: "s" };
const move = { Motion: [12, 21] };

test("a mouse release reaches a busy page before the queued key", async () => {
  const h = harness();
  for (const item of [down, move, up, key, down]) h.push(item);
  assert.deepEqual(h.sent, [down, move, up]);
  await h.ack();
  assert.equal(h.sent.length, 3);
  await h.ack();
  assert.equal(h.sent.at(-1), key);
  await h.ack();
  assert.equal(h.sent.at(-1), down);
  await h.ack();
  assert.equal(h.timers(), 0);
});

test("only adjacent motion events are coalesced behind an edit", async () => {
  const h = harness();
  h.push(key);
  for (let x = 0; x < 500; x++) h.push({ Motion: [x, 20] });
  h.push(down);
  h.push(move);
  h.push(up);
  await h.ack();
  assert.deepEqual(h.sent, [key, { Motion: [499, 20] }, down, move, up]);
});

test("a timed out press cannot release text into a different field", async () => {
  const h = harness();
  h.push(down);
  h.push(key);
  h.tick(1000);
  assert.equal(h.interrupts(), 1);
  h.push(key);
  await h.ack();
  assert.deepEqual(h.sent, [down]);
  h.push(down);
  h.push(key);
  await h.ack();
  assert.deepEqual(h.sent, [down, down, key]);
});

test("a site dialog drops buffered typing without timing out the page", async () => {
  const h = harness();
  h.push(key);
  h.push(down);
  h.setDialog(true);
  h.push(move);
  h.push(up);
  h.push(key);
  h.tick(90000);
  assert.equal(h.timers(), 0);
  assert.equal(h.interrupts(), 0);
  assert.deepEqual(h.sent, [key]);
  h.setDialog(false);
  h.push(key);
  await h.ack(false); // The key which opened the dialog.
  assert.equal(h.timers(), 1);
  await h.ack();
  assert.equal(h.timers(), 0);
  assert.equal(h.interrupts(), 0);
  assert.deepEqual(h.sent, [key, key]);
});

test("showing a dialog after a stalled key still requires a new click", async () => {
  const h = harness();
  h.push(key);
  h.tick(1000);
  h.setDialog(true);
  h.push(down);
  h.setDialog(false);
  h.push(key);
  await h.ack();
  assert.equal(h.interrupts(), 1);
  assert.deepEqual(h.sent, [key]);
  h.push(down);
  h.push(key);
  await h.ack();
  assert.deepEqual(h.sent, [key, down, key]);
  await h.ack();
});

test("late replies cannot clear a new page's queue", async () => {
  for (const discard of ["clear", "replace"]) {
    const h = harness();
    h.push(key);
    h.push(down);
    h[discard]();
    h.push(down);
    h.push(key);
    await h.ack(false);
    assert.deepEqual(h.sent, [key, down]);
    await h.ack();
    assert.deepEqual(h.sent, [key, down, key]);
    assert.equal(h.interrupts(), 0);
  }
});

test("a page replacement discards edits even without another action", async () => {
  const h = harness();
  h.push(down);
  h.push(key);
  h.replace();
  await h.ack();
  assert.deepEqual(h.sent, [down]);
  assert.equal(h.timers(), 0);
});

test("a stalled queue has bounds on age and length", async () => {
  const h = harness();
  for (let i = 0; i < 10; i++) h.push(key);
  for (let i = 0; i < 4; i++) {
    h.tick(550);
    await h.ack();
  }
  assert.equal(h.interrupts(), 1);
  assert.equal(h.sent.length, 4);
  const backlog = harness();
  for (let i = 0; i < 300; i++) backlog.push(key);
  assert.equal(backlog.interrupts(), 1);
  await backlog.ack();
  assert.deepEqual(backlog.sent, [key]);
});

test("a hidden pane cannot deliver a pending edit on a later focus event", async () => {
  const Actor = vm.runInNewContext(
    source("MellowChild.sys.mjs").replaceAll("export ", "") + "\nMellowChild",
    { JSWindowActorChild: class {} },
  );
  for (const reason of ["cancel", "field", "navigation", "destroy", "ready"]) {
    let focus = false;
    let wake;
    const sent = [];
    const actor = new Actor();
    actor.manager = { isCurrentGlobal: true };
    actor.document = { activeElement: {}, hasFocus: () => focus };
    actor.keys = (data) => sent.push(data);
    actor.contentWindow = { setTimeout: (callback) => (wake = callback) };
    const done = actor.receiveMessage({ name: "Keyboard", data: key });
    if (reason === "destroy") actor.didDestroy();
    if (reason === "cancel") actor.receiveMessage({ name: "CancelKeyboard" });
    if (reason === "field") actor.document.activeElement = {};
    if (reason === "navigation") actor.manager.isCurrentGlobal = false;
    focus = true;
    wake();
    assert.equal(await done, reason === "ready");
    assert.deepEqual(sent, reason === "ready" ? [key] : []);
  }
});
test("a finished composition ignores a later end or cancel for that field", async () => {
  const sent = [];
  const replies = [];
  const actor = {
    sendQuery(name, action) {
      sent.push([name, action]);
      return new Promise((resolve) => replies.push(resolve));
    },
    sendAsyncMessage(...args) {
      sent.push(args);
    },
  };
  const page = {
    isCurrentGlobal: true,
    documentURI: { spec: "https://example.test/" },
    getActor: () => actor,
  };
  const browser = { browsingContext: { currentWindowGlobal: page } };
  const make = vm.runInNewContext(
    source("order.js") + "\n" + source("input.js") + "\nmakeInput",
    {
      browser,
      ChromeUtils: {
        importESModule: () => ({ listenToPage() {} }),
      },
      Services: { focus: {} },
      window: { setTimeout, clearTimeout },
      closed: false,
      performance,
      web: () => true,
    },
  );
  const input = make({ active: browser }, {}, () => {});
  const start = { Compose: { initial: true, text: "か" } };
  const ack = async () => {
    replies.shift()(true);
    await new Promise((resolve) => setImmediate(resolve));
  };
  for (const end of [
    { CommitComposition: "火" },
    "FinishComposition",
    "CancelComposition",
  ]) {
    sent.length = 0;
    input.web(start);
    input.web(end);
    await ack();
    await ack();
    input.web("FinishComposition");
    input.cancel();
    assert.deepEqual(sent, [
      ["Keyboard", start],
      ["Keyboard", end],
    ]);
  }

  sent.length = 0;
  input.web(start);
  input.web("FinishComposition");
  await ack();
  input.cancel();
  input.web(start);
  await ack(); // The first field's late acknowledgement.
  await ack();
  input.cancel();
  assert.deepEqual(sent, [
    ["Keyboard", start],
    ["Keyboard", "FinishComposition"],
    ["CancelKeyboard"],
    ["Keyboard", "CancelComposition"],
    ["Keyboard", start],
    ["Keyboard", "CancelComposition"],
  ]);
});
test("late network progress revokes link grants but keeps input with its document", async () => {
  const events = [];
  const replies = [];
  const edits = [];
  const link = { url: "https://example.test/next" };
  let report;
  const actor = {
    async sendQuery(_, action) {
      edits.push(action.Text);
      return true;
    },
  };
  const page = {
    isCurrentGlobal: true,
    documentURI: { spec: "https://example.test/" },
    getActor: () => actor,
  };
  const root = { currentWindowGlobal: page };
  root.top = root;
  const browser = {
    browsingContext: root,
    getBoundingClientRect: () => ({ top: 0, left: 0 }),
    focus() {},
  };
  const make = vm.runInNewContext(
    source("order.js") + "\n" + source("input.js") + "\nmakeInput",
    {
      attached: null,
      browser,
      gBrowser: { selectedBrowser: browser },
      ChromeUtils: {
        importESModule: () => ({
          listenToPage(_, listener) {
            report = listener;
          },
        }),
      },
      Services: { focus: {} },
      MouseEvent: { MOZ_SOURCE_MOUSE: 1 },
      window: {
        setTimeout,
        clearTimeout,
        synthesizeMouseEvent(_type, _x, _y, _mods, _flags, done) {
          if (done) replies.push(done);
        },
      },
      emit: (event) => events.push(event),
      performance,
      closed: false,
      web: () => true,
      logFailure: assert.fail,
    },
  );
  const input = make(
    { active: browser, menu: { control: () => false } },
    { click: () => false, keys: () => false },
    () => {},
    async (url, source) => url === link.url && source === page.documentURI.spec,
  );
  const click = (button) => {
    for (const down of [true, false])
      input.web({ Click: { button, down, count: 1, modifiers: 0 } });
  };
  const release = async () => {
    for (const done of replies.splice(0)) done();
    await new Promise((resolve) => setImmediate(resolve));
  };
  click("Left");
  report(browser, "Open", link, page);
  await release();
  assert.equal(events.at(-1).Open.url, link.url);
  click("Right");
  report(browser, "Context", link);
  await release();
  assert.equal(events.at(-1).Context.link, link.url);

  click("Right");
  click("Left");
  input.web({ Text: "after the download" });
  input.loadStarted();
  report(browser, "Open", link, page);
  report(browser, "Context", link);
  assert.equal(events.length, 2);
  assert.deepEqual(edits, []);
  await release();
  assert.deepEqual(edits, ["after the download"]);

  click("Left");
  input.web({ Text: "previous page" });
  input.loadStarted();
  root.currentWindowGlobal = { ...page };
  await release();
  assert.deepEqual(edits, ["after the download"]);
});
test("Gecko confirms only the new viewport's own paint", async () => {
  const Actor = vm.runInNewContext(
    source("MellowChild.sys.mjs").replaceAll("export ", "") + "\nMellowChild",
    { JSWindowActorChild: class {} },
  );
  for (const reason of [
    "ready",
    "static",
    "replaced",
    "destroyed",
    "timeout",
  ]) {
    const actor = new Actor();
    actor.manager = { isCurrentGlobal: true };
    actor.browsingContext = {};
    let wake;
    let render;
    let paint;
    const win = {
      setTimeout: (callback) => (wake = callback),
      clearTimeout: () => (wake = undefined),
      requestAnimationFrame: (callback) => (render = callback),
      cancelAnimationFrame: () => (render = undefined),
      windowRoot: {
        addEventListener: (_, callback) => (paint = callback),
        removeEventListener: () => (paint = undefined),
      },
      windowUtils: {
        updateLayerTree() {},
        isMozAfterPaintPending: reason !== "static",
        lastTransactionId: 7,
      },
    };
    actor.contentWindow = win;
    const request = () => actor.receiveMessage({ name: "Painted" });
    const first = request();
    render();
    if (reason !== "static") {
      const current = { target: win, isTrusted: true, transactionId: 7 };
      paint({ ...current, target: {} });
      paint({ ...current, isTrusted: false });
      paint({ ...current, transactionId: 6 });
      if (reason === "destroyed") actor.didDestroy();
      if (reason === "timeout") wake();
      if (reason === "ready") paint(current);
      if (reason === "replaced") {
        const previous = paint;
        const second = request();
        render();
        previous(current);
        paint(current);
        assert.equal(await second, true);
      }
    }
    assert.equal(await first, reason === "ready" || reason === "static");
    assert.equal(paint, undefined);
    assert.equal(render, undefined);
    assert.equal(wake, undefined);
  }
});
test("sign-in sends only a focus generation for eligible top-level fields", async () => {
  const Actor = vm.runInNewContext(
    source("MellowChild.sys.mjs").replaceAll("export ", "") + "\nMellowChild",
    { JSWindowActorChild: class {} },
  );
  const field = {
    localName: "input",
    namespaceURI: "http://www.w3.org/1999/xhtml",
    type: "password",
    get value() {
      throw new Error("Read a password field");
    },
  };
  const events = [];
  const delivered = [];
  const actor = new Actor();
  actor.browsingContext = { parent: null };
  actor.manager = { isCurrentGlobal: true };
  let focused = true;
  actor.document = { activeElement: field, hasFocus: () => focused };
  actor.keys = (event) => delivered.push(event);
  actor.sendAsyncMessage = (name, data) => {
    if (name === "SignInField") events.push(data);
  };
  function signal(type, trusted = true) {
    actor.handleEvent({ type, isTrusted: trusted, composedTarget: field });
  }
  function type(id) {
    return actor.receiveMessage({
      name: "SignIn",
      data: { field: id, action: { Text: "x" } },
    });
  }
  signal("focusin", false);
  assert.deepEqual(events, []);
  signal("focusin");
  assert.deepEqual(events, [1]);
  assert.equal(await type(1), true);
  field.disabled = true;
  assert.equal(await type(1), false);
  field.disabled = false;
  actor.document.activeElement = { type: "password" };
  assert.equal(await type(1), false);
  actor.document.activeElement = field;
  // A blur and refocus of the same element while the actor waits for
  // keyboard.enter must invalidate the earlier guarded input.
  focused = false;
  let wake;
  actor.contentWindow = { setTimeout: (fn) => (wake = fn) };
  const pending = type(1);
  signal("focusout");
  signal("focusin");
  focused = true;
  wake();
  assert.equal(await pending, false);
  assert.deepEqual(events, [1, null, 2]);
  assert.equal(await type(1), false);
  assert.equal(await type(2), true);
  actor.browsingContext.parent = {};
  assert.equal(await type(2), false);
  signal("focusin");
  assert.equal(events.at(-1), null);
  actor.browsingContext.parent = null;
  field.type = "file";
  signal("focusin");
  assert.equal(events.at(-1), null);
  assert.deepEqual(delivered, [{ Text: "x" }, { Text: "x" }]);
});

test("a question waits for the keys before it, and nothing waits for it", async () => {
  const h = harness();
  const heard = [];
  const ask = (name) => ({ Ask: () => heard.push(name) });
  h.push(key);
  h.push(ask("first"));
  h.push(key);
  assert.deepEqual(heard, []);
  await h.ack();
  assert.deepEqual(heard, ["first"]);
  assert.equal(h.sent.length, 2);
  h.push(ask("second"));
  assert.deepEqual(heard, ["first"]);
  await h.ack();
  assert.deepEqual(heard, ["first", "second"]);
});

test("a question is given up with the input around it", async () => {
  const h = harness();
  let lost = 0;
  h.push(key);
  h.push({ Ask: () => assert.fail() }, null, () => lost++);
  h.clear();
  assert.equal(lost, 1);
  await h.ack();
  h.push(key);
  h.push({ Ask: () => assert.fail() }, null, () => lost++);
  h.replace();
  await h.ack();
  assert.equal(lost, 2);
});

test("linked input checks its page when its turn comes, not when it arrives", async () => {
  const h = harness();
  let there = true;
  let dropped = 0;
  h.push(key);
  h.push(
    down,
    () => there,
    () => dropped++,
  );
  there = false;
  await h.ack();
  assert.deepEqual(h.sent, [key]);
  assert.equal(dropped, 1);
  there = true;
  h.push(
    down,
    () => there,
    () => dropped++,
  );
  assert.deepEqual(h.sent, [key, down]);
  assert.equal(dropped, 1);
});
