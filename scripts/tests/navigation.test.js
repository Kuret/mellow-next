"use strict";
const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");
const source = (name) =>
  fs.readFileSync(
    path.resolve(
      __dirname,
      "../../android/app/src/main/assets/navigation",
      name,
    ),
    "utf8",
  );

function background(relayed = [], scripts = async () => []) {
  const events = {};
  const register = (name) => ({
    addListener(fn) {
      const before = events[name];
      events[name] = (...args) => {
        before?.(...args);
        return fn(...args);
      };
    },
  });
  const asks = [];
  events.ask = (message, from) => {
    const replies = asks.map((fn) => fn(message, from));
    return replies.find((reply) => reply !== undefined);
  };
  const browser = {
    runtime: { id: "local", onMessage: { addListener: (fn) => asks.push(fn) } },
    tabs: {
      onRemoved: register("close"),
      executeScript: (...args) => scripts(...args),
      sendMessage: async (...args) => {
        relayed.push(structuredClone(args));
      },
    },
    webNavigation: {
      onBeforeNavigate: register("navigate"),
      onCommitted: register("commit"),
    },
    webRequest: {
      onBeforeRequest: register("start"),
      onResponseStarted: register("response"),
      onCompleted: register("complete"),
      onErrorOccurred: register("error"),
    },
  };
  const window = { browser, setTimeout: setImmediate, URL };
  Object.defineProperty(window, "top", { value: window, configurable: false });
  vm.runInNewContext(source("requests.js"), window);
  events.commit({ ...nav, documentId: sender.documentId });
  return events;
}
const methodQuery = { type: "method", entry: null };
const nav = {
  url: "https://one.test/a",
  tabId: 7,
  frameId: 0,
  requestId: "first",
  method: "GET",
};
const sender = {
  id: "local",
  documentId: "first-document",
  tab: { id: 7 },
  url: nav.url,
  frameId: 0,
};

test("a top-level GET only authorizes its own active tab", async () => {
  const { start, response, ask, error, close } = background();
  assert.equal(await ask(methodQuery, sender), false);
  start(nav);
  assert.equal(await ask(methodQuery, sender), false);
  response(nav);
  assert.equal(
    await ask(methodQuery, { ...sender, url: nav.url + "#part" }),
    true,
  );
  for (const other of [
    { tab: { id: 8 } },
    { tab: { id: 7, incognito: true } },
    { frameId: 2 },
    { id: "other" },
    { documentId: undefined },
    { documentId: "other-document" },
    { url: nav.url + "?new" },
  ]) {
    assert.ok(!(await ask(methodQuery, { ...sender, ...other })));
  }
  assert.ok(!(await ask("write", sender)));
  error({ ...nav, requestId: "stale" });
  assert.ok(await ask(methodQuery, sender));
  error(nav);
  assert.ok(!(await ask(methodQuery, sender)));
  start(nav);
  response(nav);
  close(7);
  assert.ok(!(await ask(methodQuery, sender)));
});

test("a redirected POST stays local until a separate GET", async () => {
  const { start, response, ask } = background();
  start({ ...nav, method: "POST" });
  assert.equal(await ask(methodQuery, sender), false);
  start(nav);
  response(nav);
  assert.equal(await ask(methodQuery, sender), false);
  start({ ...nav, requestId: "next" });
  response({ ...nav, requestId: "next" });
  assert.equal(await ask(methodQuery, sender), true);
});

test("a reload needs proof for the original visit as well as a fresh GET", async () => {
  const { start, response, commit, ask } = background();
  async function visit(requestId, transitionType, entry, method = "GET") {
    const event = { ...nav, requestId, method };
    const documentId = "doc-" + requestId;
    start(event);
    response(event);
    commit({ ...event, documentId, transitionType });
    return ask({ type: "method", entry }, { ...sender, documentId });
  }
  assert.equal(await visit("post", "form_submit", "entry-form", "POST"), false);
  assert.equal(await visit("private", "reload", "entry-form"), false);
  assert.equal(await visit("again", "reload", "entry-form"), false);
  assert.equal(await visit("fresh", "link", "entry-link"), true);
  assert.equal(await visit("refresh", "reload", "entry-link"), true);
  assert.equal(await visit("refresh-again", "reload", "entry-link"), true);
});

test("a local refresh can arrive before its GET without blocking the next link", async () => {
  const { start, response, commit, ask } = background();
  commit({ ...nav, documentId: "local", transitionType: "reload" });
  const result = ask(methodQuery, { ...sender, documentId: "local" });
  start(nav);
  response(nav);
  assert.equal(await result, false);
  const resend = { ...sender, documentId: "other-visit" };
  commit({ ...nav, documentId: resend.documentId, transitionType: "link" });
  assert.equal(await ask(methodQuery, resend), false);
  const next = { ...nav, url: "https://two.test/other", requestId: "other" };
  commit({ ...next, documentId: "other", transitionType: "link" });
  const proof = ask(methodQuery, { ...sender, documentId: "other", url: next.url });
  start(next);
  response(next);
  assert.equal(await proof, true);
});

test("an earlier unrelated response can arrive before the next link's request", async () => {
  const { start, response, commit, ask } = background();
  start(nav);
  response(nav);
  const next = { ...nav, url: "https://one.test/b", requestId: "other" };
  commit({ ...next, documentId: "other", transitionType: "link" });
  const proof = ask(methodQuery, { ...sender, documentId: "other", url: next.url });
  start(next);
  response(next);
  assert.equal(await proof, true);
});

test("a second request cannot turn an overlapping POST into a shareable GET", async () => {
  const { start, response, complete, ask, error } = background();
  const next = { ...nav, requestId: "other" };
  start({ ...nav, method: "POST", url: "https://two.test/submit" });
  start(next);
  error(next);
  start({ ...nav, url: "https://two.test/forward" });
  start(nav);
  response(nav);
  complete(nav);
  assert.equal(await ask(methodQuery, sender), false);
  start(next);
  response(nav);
  assert.equal(await ask(methodQuery, sender), false);
  response(next);
  complete(next);
  assert.equal(await ask(methodQuery, sender), true);
});

test("only a matching response proves a top-level GET", async () => {
  const { start, response, ask, close, commit } = background();
  for (const other of [
    { method: "POST" },
    { url: "https://two.test/elsewhere" },
    { requestId: "stale" },
    { incognito: true },
    { frameId: 1 },
  ]) {
    start(nav);
    response({ ...nav, ...other });
    assert.equal(await ask(methodQuery, sender), false);
    close(nav.tabId);
    commit({ ...nav, documentId: sender.documentId });
  }
  response(nav);
  assert.equal(await ask(methodQuery, sender), false);
});

test("a document can ask before its final redirect reaches the extension", async () => {
  const { start, response, ask } = background();
  start({ ...nav, url: "https://two.test/redirect" });
  const result = ask(methodQuery, sender);
  start(nav);
  response(nav);
  assert.equal(await result, true);
  assert.equal(
    await ask(methodQuery, { ...sender, documentId: "next-document" }),
    false,
  );
});

test("a committed document can arrive before any network callbacks", async () => {
  const { start, response, ask } = background();
  const result = ask(methodQuery, sender);
  start(nav);
  response(nav);
  assert.equal(await result, true);
});

test("a redirected form cannot reuse a GET for its receipt", async () => {
  const { start, response, ask, commit } = background();
  start(nav);
  response(nav);
  commit({
    ...nav,
    documentId: sender.documentId,
    transitionType: "form_submit",
    transitionQualifiers: ["server_redirect"],
  });
  assert.equal(await ask(methodQuery, sender), false);
});

test("a stale document cannot claim a later GET once another page commits", async () => {
  const { start, response, ask, commit } = background();
  const result = ask(methodQuery, sender);
  commit({ ...nav, documentId: "second" });
  start(nav);
  response(nav);
  assert.equal(await result, false);
  assert.equal(await ask(methodQuery, { ...sender, documentId: "second" }), true);
});

test("a late method reply cannot borrow a later GET to the same URL", async () => {
  const { start, response, commit, ask } = background();
  start(nav);
  const result = ask(methodQuery, sender);
  const next = { ...nav, requestId: "next" };
  start(next);
  response(next);
  assert.equal(await result, false);
  commit({ ...next, documentId: "next-document" });
  assert.equal(
    await ask(methodQuery, { ...sender, documentId: "next-document" }),
    true,
  );
});

test("bounded non-GET evidence fails closed only in the affected tab", async () => {
  const { start, response, complete, ask, close, commit } = background();
  for (let n = 0; n < 100; ++n) {
    const post = { ...nav, requestId: String(n), method: "POST" };
    start(post);
    complete(post);
  }
  start(nav);
  response(nav);
  assert.equal(await ask(methodQuery, sender), true);
  for (let n = 0; n < 100; ++n) {
    start({ ...nav, requestId: "pending" + n, method: "POST" });
  }
  start(nav);
  response(nav);
  assert.equal(await ask(methodQuery, sender), false);
  const other = { ...nav, tabId: 8 };
  start(other);
  response(other);
  commit({ ...other, documentId: sender.documentId });
  assert.equal(await ask(methodQuery, { ...sender, tab: { id: 8 } }), true);
  close(nav.tabId);
  commit({ ...nav, documentId: sender.documentId });
  start(nav);
  response(nav);
  assert.equal(await ask(methodQuery, sender), true);
});

const reload = { transitionType: "reload" };
const traverse = { transitionQualifiers: ["forward_back"] };
const formRedirect = {
  transitionType: "form_submit",
  transitionQualifiers: ["server_redirect"],
};
const fromForm = { ...formRedirect, postFrom: "https://one.test/send" };
const post = { transitionType: "form_submit", method: "POST" };

// Simulate a network load with fresh request and document IDs. An entry ID
// follows a history visit across loads, even if another visit has the same URL.
function visits() {
  const events = background();
  let seq = 0;
  let active;
  function commitEntry({
    url = nav.url,
    tabId = nav.tabId,
    method = "GET",
    postFrom,
    transitionType = "link",
    transitionQualifiers,
  } = {}) {
    const requestId = "req-" + ++seq;
    const documentId = "doc-" + seq;
    const request = { ...nav, url, tabId, requestId, method };
    if (postFrom) events.start({ ...request, url: postFrom, method: "POST" });
    events.start(request);
    events.response(request);
    events.complete(request);
    events.commit({ ...nav, url, tabId, documentId, transitionType, transitionQualifiers });
    active = { ...sender, tab: { id: tabId }, url, documentId };
    return active;
  }
  function load(entry, options) {
    const message = entry === undefined ? { type: "method" } : { type: "method", entry };
    return events.ask(message, commitEntry(options));
  }
  return { ...events, commitEntry, load, icon: () => events.ask("icon", active) };
}

test("Back and Forward distinguish an ordinary page from a form receipt", async () => {
  const { load, icon } = visits();
  const home = { url: "https://one.test/entry" };
  const receipt = { url: "https://one.test/receipt" };
  assert.equal(await load("home", home), true);
  assert.equal(await load("receipt", { ...receipt, ...fromForm }), false);
  assert.equal(await load("home", { ...home, ...traverse }), true);
  assert.equal(await icon(), true);
  assert.equal(await load("receipt", { ...receipt, ...traverse }), false);

  assert.equal(await load("next", { url: "https://one.test/next" }), true);
  assert.equal(await load("receipt", { ...receipt, ...traverse }), false);
  assert.equal(await icon(), false);
  assert.equal(await load("receipt", { ...receipt, ...reload }), false);
  // Some returns omit forward_back.
  assert.equal(await load("receipt", receipt), false);
});

test("a separate normal visit to the same URL syncs while the form visit stays local", async () => {
  const { load } = visits();
  assert.equal(await load("form", fromForm), false);
  assert.equal(await load("form", reload), false);
  assert.equal(await load("ordinary"), true);
  assert.equal(await load("ordinary", reload), true);
  assert.equal(await load("form", traverse), false);
  assert.equal(await load("ordinary", traverse), true);
  assert.equal(await load("direct", post), false);
  assert.equal(await load("direct", { method: "POST", ...reload }), false);
  assert.equal(await load("after-post"), true);
});

test("reloads stay bound to the visited entry even after a bfcache restore", async () => {
  const { load } = visits();
  const home = { url: "https://one.test/home" };
  const receipt = { url: "https://one.test/receipt" };
  assert.equal(await load("home", home), true);
  assert.equal(await load("form", { ...receipt, ...post }), false);
  assert.equal(await load("next", { url: "https://one.test/next" }), true);
  // Back from the cache can leave onCommitted pointing at the next page.
  assert.equal(await load("form", { ...receipt, ...reload }), false);
  assert.equal(await load("home", { ...home, ...reload }), true);
});

test("late callbacks on reload or Back respect single-document claim without transferring candidates", async () => {
  const { start, response, error, commit, ask } = background();
  // Establish one verified visit.
  start(nav);
  response(nav);
  commit({ ...nav, documentId: "doc-1", transitionType: "link" });
  assert.equal(
    await ask({ type: "method", entry: "e-1" }, { ...sender, documentId: "doc-1" }),
    true,
  );

  // Late commit and late GET on reload wait past doc-1's claimed request.
  const reloadProof = ask(
    { type: "method", entry: "e-1" },
    { ...sender, documentId: "doc-2" },
  );
  commit({ ...nav, documentId: "doc-2", transitionType: "reload" });
  const reloadReq = { ...nav, requestId: "req-reload" };
  start(reloadReq);
  response(reloadReq);
  assert.equal(await reloadProof, true);

  // A second document cannot claim doc-2's already-claimed request without its own GET.
  commit({ ...nav, documentId: "doc-3", transitionType: "reload" });
  assert.equal(
    await ask({ type: "method", entry: "e-1" }, { ...sender, documentId: "doc-3" }),
    false,
  );

  // Once a matching candidate is chosen and errors, it never transfers to a later request.
  const errReq = { ...nav, requestId: "req-err" };
  start(errReq);
  commit({ ...nav, documentId: "doc-4", transitionType: "reload" });
  const stuck = ask(
    { type: "method", entry: "e-1" },
    { ...sender, documentId: "doc-4" },
  );
  error(errReq);
  const laterReq = { ...nav, requestId: "req-later" };
  start(laterReq);
  response(laterReq);
  assert.equal(await stuck, false);

  // Late Back waits past an earlier unrelated response before claiming its own GET.
  const backUrl = "https://one.test/other";
  const backProof = ask(
    { type: "method", entry: "e-1" },
    { ...sender, documentId: "doc-5", url: backUrl },
  );
  commit({
    ...nav,
    url: backUrl,
    documentId: "doc-5",
    transitionQualifiers: ["forward_back"],
  });
  const backReq = { ...nav, url: backUrl, requestId: "req-back" };
  start(backReq);
  response(backReq);
  assert.equal(await backProof, true);
});

test("a reload or Back requires an entry ID even when a normal link just synced", async () => {
  const { load, icon } = visits();
  for (const entry of [undefined, null, ""]) {
    assert.equal(await load(entry), true);
    assert.equal(await load(entry, reload), false);
    assert.equal(await load(entry, traverse), false);
  }
  assert.equal(await load("known"), true);
  assert.equal(await load(null, reload), false);
  assert.equal(await load(null, traverse), false);
  assert.equal(await load("known", reload), true);
  assert.equal(await icon(), true);
});

test("an early icon lookup cannot decide whether a visit should sync", async () => {
  const { start, response, commit, ask } = background();
  const proof = { type: "method", entry: "stable" };
  start(nav);
  response(nav);
  const initialIcon = ask("icon", sender);
  assert.equal(await ask(proof, sender), true);
  assert.equal(await initialIcon, true);

  const next = { ...sender, documentId: "refreshed" };
  const refresh = { ...nav, requestId: "again" };
  commit({ ...refresh, documentId: next.documentId, transitionType: "reload" });
  const result = ask(proof, next);
  const icon = ask("icon", next);
  start(refresh);
  response(refresh);
  assert.equal(await result, true);
  assert.equal(await icon, true);

  const privateDoc = { ...next, documentId: "other" };
  start({ ...nav, requestId: "new" });
  response({ ...nav, requestId: "new" });
  commit({ ...nav, documentId: privateDoc.documentId, transitionQualifiers: ["forward_back"] });
  const stale = ask("icon", privateDoc);
  assert.equal(await ask({ type: "method", entry: "unknown" }, privateDoc), false);
  assert.equal(await stale, false);
});

test("bounded per-tab visit state evicts old entries and cleans up on tab close", async () => {
  const { load, commit, close } = visits();
  for (let i = 0; i < 70; ++i) {
    assert.equal(await load("v-" + i), true);
  }
  for (const transition of [traverse, reload]) {
    assert.equal(await load("v-0", transition), false);
    assert.equal(await load("v-69", transition), true);
  }

  for (let i = 0; i < 70; ++i) {
    assert.equal(await load("l-" + i, formRedirect), false);
  }
  assert.equal(await load("l-0", traverse), false);
  assert.equal(await load("l-0", reload), false);
  commit({ ...nav, url: "about:blank", documentId: "doc-blank" });
  assert.equal(await load("v-69", traverse), true);

  assert.equal(await load("other", { tabId: 8 }), true);
  close(7);
  assert.equal(await load("v-69", reload), false);
  assert.equal(await load("v-69", traverse), false);
  assert.equal(await load("other", { tabId: 8, ...reload }), true);
});

test("address rewrites preserve visit proof only for verified unedited documents", async () => {
  const bg = visits();

  function mountDocument({ documentId, url, entryId, beforeResolve }) {
    const nativeEvents = [];
    const winEvents = {};
    const navEvents = {};
    const current = { id: entryId };
    const navigation = {
      get currentEntry() {
        return current;
      },
      addEventListener(name, fn) {
        navEvents[name] = fn;
      },
    };
    const win = {
      navigation,
      addEventListener(name, fn) {
        winEvents[name] = fn;
      },
    };
    win.top = win;
    let currentUrl = url;
    const browser = {
      runtime: {
        onMessage: { addListener() {} },
        sendNativeMessage: async (target, event) =>
          nativeEvents.push([target, event]),
        sendMessage: async (message) => {
          const reply = bg.ask(message, {
            ...sender,
            documentId,
            url: currentUrl,
          });
          if (beforeResolve && message?.type === "method") {
            beforeResolve({
              rewrite(nextUrl, nextId) {
                currentUrl = nextUrl;
                current.id = nextId;
              },
            });
          }
          return reply;
        },
      },
    };
    vm.runInNewContext(source("document.js"), { browser, window: win });
    return {
      nativeEvents,
      winEvents,
      rewrite(nextUrl, nextId) {
        currentUrl = nextUrl;
        current.id = nextId;
        navEvents.currententrychange?.();
      },
    };
  }

  async function flush() {
    for (let i = 0; i < 6; ++i) {
      await new Promise((resolve) => setImmediate(resolve));
    }
  }

  // Verified normal GET -> pushState rewrite -> reload and Back both sync.
  const { documentId: startDoc } = bg.commitEntry({ url: "https://one.test/start" });
  const page = mountDocument({
    documentId: startDoc,
    url: "https://one.test/start",
    entryId: "e-start",
  });
  await flush();
  assert.deepEqual(page.nativeEvents, [["mellow_navigation", "get"]]);
  page.rewrite("https://one.test/step-2", "e-step-2");
  await flush();

  // After a trusted edit, further rewrites are not registered for reload or Back.
  page.winEvents.input({ isTrusted: true });
  page.rewrite("https://one.test/draft", "e-draft");
  await flush();
  assert.deepEqual(page.nativeEvents, [
    ["mellow_navigation", "get"],
    ["mellow_navigation", "edited"],
  ]);

  // Cross-origin, stale-document, and overlong entry registrations are ignored.
  bg.ask(
    { type: "entry", entry: "e-evil-origin" },
    { ...sender, documentId: startDoc, url: "https://two.test/step-2" },
  );
  bg.ask(
    { type: "entry", entry: "e-stale" },
    { ...sender, documentId: "doc-stale", url: "https://one.test/step-2" },
  );
  bg.ask(
    { type: "entry", entry: "x".repeat(200) },
    { ...sender, documentId: startDoc, url: "https://one.test/step-2" },
  );

  const step = { url: "https://one.test/step-2" };
  assert.equal(await bg.load("e-step-2", { ...step, ...reload }), true);
  assert.equal(await bg.load("e-step-2", { ...step, ...traverse }), true);
  for (const denied of ["e-draft", "e-evil-origin", "e-stale", "x".repeat(200)]) {
    const draft = { url: "https://one.test/draft", ...reload };
    assert.equal(await bg.load(denied, draft), false);
  }

  // replaceState before the method reply still registers the rewritten entry.
  mountDocument({
    ...bg.commitEntry({ url: "https://one.test/clean?utm=1" }),
    entryId: "e-utm",
    beforeResolve: ({ rewrite }) => rewrite("https://one.test/clean", "e-clean"),
  });
  await flush();
  const clean = { url: "https://one.test/clean" };
  assert.equal(await bg.load("e-clean", { ...clean, ...reload }), true);

  // The receipt's new history entry must stay local on reload and Back.
  const form = bg.commitEntry({ url: "https://one.test/receipt", ...formRedirect });
  const receiptPage = mountDocument({ ...form, entryId: "e-receipt" });
  await flush();
  assert.deepEqual(receiptPage.nativeEvents, []);
  const review = { url: "https://one.test/review" };
  receiptPage.rewrite(review.url, "e-review");
  await flush();
  bg.ask({ type: "entry", entry: "e-review" }, { ...form, ...review });
  assert.equal(await bg.load("e-review", { ...review, ...reload }), false);
  assert.equal(await bg.load("e-next", { url: "https://one.test/next" }), true);
  assert.equal(await bg.load("e-review", { ...review, ...traverse }), false);
});

test("the content script only reports a method or a trusted edit", async () => {
  const sent = [];
  const messages = [];
  const events = {};
  const window = {
    addEventListener(key, fn) {
      events[key] = fn;
    },
  };
  window.top = window;
  const browser = {
    runtime: {
      onMessage: { addListener() {} },
      sendNativeMessage: async (target, event) => sent.push([target, event]),
      sendMessage: async (message) => {
        messages.push(message);
        return true;
      },
    },
  };
  vm.runInNewContext(source("document.js"), { browser, window });
  await new Promise((resolve) => setImmediate(resolve));
  events.input({ isTrusted: false, value: "sensitive" });
  events.input({ isTrusted: true, value: "sensitive" });
  events.change({ isTrusted: true });
  events.pageshow({ isTrusted: false, persisted: true });
  events.pageshow({ isTrusted: true, persisted: false });
  events.pageshow({ isTrusted: true, persisted: true });
  assert.deepEqual(
    messages.map((message) => ({ ...message })),
    [{ type: "method", entry: null }],
  );
  assert.deepEqual(sent, [
    ["mellow_navigation", "get"],
    ["mellow_navigation", "edited"],
    ["mellow_navigation", "get"],
    ["mellow_navigation", "edited"],
  ]);

  // A throwing navigation.currentEntry getter still falls back to entry: null safely.
  const brokenSent = [];
  const brokenMessages = [];
  const brokenWindow = {
    navigation: {
      get currentEntry() {
        throw new Error("unavailable");
      },
    },
    addEventListener() {},
  };
  brokenWindow.top = brokenWindow;
  vm.runInNewContext(source("document.js"), {
    browser: {
      runtime: {
        onMessage: { addListener() {} },
        sendNativeMessage: async (target, event) =>
          brokenSent.push([target, event]),
        sendMessage: async (message) => {
          brokenMessages.push({ ...message });
          return true;
        },
      },
    },
    window: brokenWindow,
  });
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(brokenMessages, [{ type: "method", entry: null }]);
  assert.deepEqual(brokenSent, [["mellow_navigation", "get"]]);
});

function editedDocument(share, reply = () => undefined) {
  const sent = [];
  const events = {};
  const window = {
    addEventListener(key, fn) {
      assert.ok(!events[key], `one ${key} listener`);
      events[key] = fn;
    },
  };
  window.top = window;
  let relay;
  const browser = {
    runtime: {
      id: "local",
      onMessage: {
        addListener(fn) {
          relay = fn;
        },
      },
      sendNativeMessage(target, event) {
        assert.equal(target, "mellow_navigation");
        sent.push(event);
        return Promise.resolve(reply(event));
      },
      sendMessage: async () => share,
    },
  };
  vm.runInNewContext(source("document.js"), { browser, window });
  return { sent, events, relay };
}
const settle = () => new Promise((resolve) => setImmediate(resolve));

test("a restored document repeats its edit after its method", async () => {
  const restore = { isTrusted: true, persisted: true };
  const { sent, events } = editedDocument(true);
  await settle();
  events.pageshow(restore);
  assert.deepEqual(sent, ["get", "get"]);
  events.input({ isTrusted: true, data: "sensitive" });
  events.pageshow({ isTrusted: false, persisted: true });
  events.pageshow({ isTrusted: true, persisted: false });
  assert.deepEqual(sent, ["get", "get", "edited"]);
  for (let i = 0; i < 2; ++i) events.pageshow(restore);
  await settle();
  assert.deepEqual(sent.slice(3), ["get", "edited", "get", "edited"]);

  // A new document at the same address starts without an edit.
  const fresh = editedDocument(true);
  await settle();
  fresh.events.pageshow(restore);
  assert.deepEqual(fresh.sent, ["get", "get"]);

  // A form result reports its edit but never claims a GET.
  const local = editedDocument(false);
  await settle();
  local.events.input({ isTrusted: true });
  local.events.pageshow(restore);
  assert.deepEqual(local.sent, ["edited", "edited"]);
});

test("an edit repeats only when the app asks for it after the address", async () => {
  const waiting = [];
  const { sent, events } = editedDocument(false, (event) =>
    event === "edited" ? new Promise((resolve) => waiting.push(resolve)) : undefined,
  );
  events.input({ isTrusted: true });
  await settle();
  assert.deepEqual(sent, ["edited"]);
  waiting.shift()(true);
  await settle();
  assert.deepEqual(sent, ["edited", "edited"]);
  waiting.shift()(null);
  await settle();
  assert.deepEqual(sent, ["edited", "edited"]);
  assert.equal(waiting.length, 0);
});

// The mock has no sendNativeMessage, so a frame that tries to use it fails.
function embeddedFrame({ top = {}, getDocumentId = () => "top-document" } = {}) {
  const sent = [];
  const events = {};
  const window = {
    addEventListener(key, fn) {
      events[key] = fn;
    },
  };
  window.top = top ?? window;
  const browser = {
    runtime: {
      getDocumentId(target) {
        assert.equal(target, window.top);
        return getDocumentId();
      },
      sendMessage: async (message) => {
        sent.push(structuredClone(message));
      },
    },
  };
  const document = {};
  let written;
  class MutationObserver {
    constructor(fn) {
      written = fn;
    }
    observe(target, options) {
      assert.equal(target, document);
      assert.deepEqual({ ...options }, { childList: true });
    }
  }
  vm.runInNewContext(source("frame.js"), { browser, window, document, MutationObserver });
  return {
    sent,
    events,
    write() {
      for (const key of Object.keys(events)) delete events[key];
      written();
    },
  };
}

test("a frame only names its top document after a trusted edit", async () => {
  const report = { type: "frame-edited", top: "top-document" };
  for (const key of ["input", "change"]) {
    const { sent, events } = embeddedFrame();
    events.pageshow({ isTrusted: true, persisted: true });
    events[key]({ isTrusted: false, data: "sensitive" });
    assert.deepEqual(sent, []);
    events[key]({ isTrusted: true, data: "sensitive", target: { value: "sensitive" } });
    events.input({ isTrusted: true });
    events.change({ isTrusted: true });
    assert.deepEqual(sent, [report]);
    events.pageshow({ isTrusted: false, persisted: true });
    events.pageshow({ isTrusted: true, persisted: false });
    assert.deepEqual(sent, [report]);
    events.pageshow({ isTrusted: true, persisted: true });
    assert.deepEqual(sent, [report, report]);
  }
  // An editor that writes its frame removes the listeners, not the edit.
  const editor = embeddedFrame();
  editor.write();
  editor.events.input({ isTrusted: true });
  editor.write();
  editor.events.input({ isTrusted: true });
  assert.deepEqual(editor.sent, [report]);
  editor.events.pageshow({ isTrusted: true, persisted: true });
  assert.deepEqual(editor.sent, [report, report]);
  // The top document has its own script. A departed one has no ID.
  assert.deepEqual(embeddedFrame({ top: null }).events, {});
  const departed = embeddedFrame({
    getDocumentId() {
      throw new Error("unavailable");
    },
  });
  assert.deepEqual(departed.events, {});
});

test("the background passes a frame edit only to the document it names", async () => {
  const relayed = [];
  const { start, response, ask } = background(relayed);
  const frame = { ...sender, frameId: 3, documentId: "frame-document", url: "https://pay.test/" };
  const edit = { type: "frame-edited", top: sender.documentId };
  assert.equal(ask({ ...edit, url: "https://pay.test/", value: "sensitive" }, frame), undefined);
  assert.deepEqual(relayed, [[7, "frame-edited", { documentId: sender.documentId }]]);
  for (const other of [
    { id: "other" },
    { tab: undefined },
    { tab: { id: 7, incognito: true } },
    { frameId: 0 },
    { frameId: undefined },
  ]) {
    ask(edit, { ...frame, ...other });
  }
  for (const message of [null, "frame-edited", { type: "frame-edited" }, { ...edit, top: 7 }]) {
    ask(message, frame);
  }
  assert.equal(relayed.length, 1);

  // A frame still can't claim a GET, read the icon proof or register an entry.
  start(nav);
  response(nav);
  for (const message of [methodQuery, "icon", { type: "entry", entry: "e-frame" }]) {
    assert.equal(ask(message, frame), undefined);
  }
  assert.equal(relayed.length, 1);
  assert.equal(await ask(methodQuery, sender), true);
});

test("the top document reports a frame edit once and again after a cached return", async () => {
  const restore = { isTrusted: true, persisted: true };
  const { sent, events, relay } = editedDocument(true);
  await settle();
  relay("frame-edited", { id: "other" });
  for (const message of ["get", "edited", "icon:AAAA", { type: "frame-edited" }]) {
    relay(message, { id: "local" });
  }
  assert.deepEqual(sent, ["get"]);
  assert.equal(relay("frame-edited", { id: "local" }), undefined);
  relay("frame-edited", { id: "local" });
  events.input({ isTrusted: true });
  assert.deepEqual(sent, ["get", "edited"]);
  events.pageshow(restore);
  assert.deepEqual(sent, ["get", "edited", "get", "edited"]);

  // A form result stays local when one of its frames is edited.
  const local = editedDocument(false);
  await settle();
  local.relay("frame-edited", { id: "local" });
  local.events.pageshow(restore);
  assert.deepEqual(local.sent, ["edited", "edited"]);
});

test("only the edit script runs in frames and permissions stay the same", () => {
  const manifest = JSON.parse(source("manifest.json"));
  const embedded = manifest.content_scripts.filter((script) => script.all_frames);
  assert.deepEqual(
    embedded.map((script) => script.js),
    [["frame.js"]],
  );
  assert.equal(manifest.incognito, "not_allowed");
  assert.deepEqual(manifest.permissions, [
    "geckoViewAddons",
    "nativeMessaging",
    "nativeMessagingFromContent",
    "webRequest",
    "webNavigation",
    "https://*/*",
    "http://*/*",
  ]);
});

async function iconTrial(options = {}) {
  const events = [];
  const requests = [];
  const window = {};
  window.top = options.frame ? {} : window;
  const location = { href: nav.url };
  const link = {
    href: options.icon ?? "https://one.test/mark.png",
    type: options.type ?? "",
  };
  const document = { hidden: !!options.hidden, querySelectorAll: () => [link] };
  let cancelled = false;
  async function fetch(url, policy) {
    requests.push({ url, policy });
    let read = false;
    const reader = {
      async read() {
        if (read) return { done: true };
        read = true;
        return { value: new Uint8Array(options.length ?? 70) };
      },
      async cancel() {
        cancelled = true;
      },
    };
    return {
      ok: true,
      url: options.final ?? url,
      headers: { get: () => options.mime ?? "image/png" },
      body: { getReader: () => reader },
    };
  }
  async function createImageBitmap() {
    if (options.changed) location.href = "https://two.test/new";
    return { width: 24, height: 24, close() {} };
  }
  class OffscreenCanvas {
    getContext() {
      const data = new Uint8ClampedArray(24 * 24 * 4);
      data.set([1, 2, 3, 255]);
      return {
        drawImage() {},
        getImageData() {
          return { data };
        },
      };
    }
  }
  const browser = {
    runtime: {
      sendNativeMessage: async (target, event) => events.push([target, event]),
      sendMessage: async (message) => {
        assert.equal(message, "icon");
        return options.get ?? true;
      },
    },
  };
  const context = vm.createContext({
    browser,
    window,
    location,
    document,
    URL,
    AbortSignal,
    fetch,
    Blob,
    createImageBitmap,
    OffscreenCanvas,
    btoa,
  });
  vm.runInContext(
    fs.readFileSync(path.resolve(__dirname, "../../crates/session/src/site-icon.js"), "utf8"),
    context,
  );
  await vm.runInContext(source("icon.js"), context);
  return { events, requests, cancelled };
}

test("only a same-origin GET icon reaches the phone as a 24px raster", async () => {
  const { events, requests } = await iconTrial();
  assert.equal(requests.length, 1);
  assert.equal(requests[0].policy.credentials, "omit");
  assert.equal(requests[0].policy.referrerPolicy, "no-referrer");
  assert.equal(requests[0].policy.redirect, "error");
  assert.equal(events.length, 1);
  const [[app, msg]] = events;
  assert.equal(app, "mellow_navigation");
  assert.equal(msg.slice(0, 5), "icon:");
  const bytes = Buffer.from(msg.slice(5), "base64");
  assert.equal(bytes.length, 24 * 24 * 4);
  assert.deepEqual([...bytes.slice(0, 4)], [3, 2, 1, 255]);
});

test("hidden, private, embedded or unrelated documents cannot fetch an icon", async () => {
  for (const options of [
    { hidden: true },
    { get: false },
    { frame: true },
    { icon: "https://cdn.test/icon.png" },
    { icon: nav.url },
    { icon: nav.url + "#icon" },
    { icon: "bad URL" },
    { icon: "http://one.test/icon.png" },
    { icon: "data:image/png;base64,xxxx" },
    { icon: "https://me:pass@one.test/icon.png" },
    { icon: "blob:https://one.test/not-an-icon" },
    { icon: "https://one.test/icon.svg" },
    { type: "image/svg+xml" },
  ]) {
    const { events, requests } = await iconTrial(options);
    assert.deepEqual(requests, []);
    assert.deepEqual(events, []);
  }
});

test("untrusted images stay out of the bridge after a redirect or navigation", async () => {
  for (const options of [
    { final: "https://other.test/icon.png" },
    { changed: true },
    { mime: "image/svg+xml" },
    { mime: "text/html" },
    { length: 0 },
    { length: 196609 },
  ]) {
    const { events, requests, cancelled } = await iconTrial(options);
    assert.equal(requests.length, 1);
    assert.deepEqual(events, []);
    if (options.length === 196609) assert.equal(cancelled, true);
  }
});
function comparison(allow, top = true, page = {}) {
  const events = {};
  const ports = [];
  const window = {
    addEventListener(name, fn) {
      events[name] = fn;
    },
  };
  if (top) window.top = window;
  const browser = {
    runtime: {
      onMessage: {
        addListener(fn) {
          events.message = fn;
        },
      },
      sendMessage: (message) => page.send(message),
      getFrameId: (element) => page.place(element).frameId,
      getDocumentId: (element) => page.place(element).documentId,
      sendNativeMessage(app, message) {
        assert.equal(app, "mellow_navigation");
        assert.equal(message, "linked-input");
        return allow();
      },
      connectNative(app) {
        assert.equal(app, "mellow_navigation");
        const port = {
          replies: [],
          onMessage: {
            addListener(fn) {
              port.ask = fn;
            },
          },
          onDisconnect: {
            addListener(fn) {
              port.disconnected = fn;
            },
          },
          postMessage(result) {
            port.replies.push(result);
          },
          disconnect() {
            port.disconnected();
          },
        };
        ports.push(port);
        return port;
      },
    },
  };
  const doc = {};
  const mellowTarget = (at, input, guide, memory) => {
    assert.equal(at, doc);
    return page.target?.(input, memory) ?? { id: input.id };
  };
  vm.runInNewContext(source("comparison.js"), {
    window,
    browser,
    document: doc,
    mellowTarget,
  });
  return { events, ports };
}

test("linked input connects only in a native-approved top document", async () => {
  const enable = async () => true;
  const frame = comparison(enable, false);
  assert.deepEqual(frame.events, {});
  const ordinary = comparison(async () => null);
  ordinary.events.pageshow({ isTrusted: true });
  await Promise.resolve();
  assert.equal(ordinary.ports.length, 0);
  const { events, ports } = comparison(enable);
  // A cookie dialog can show long before the page has loaded.
  await settle();
  assert.equal(ports.length, 1);
  events.pageshow({ isTrusted: true });
  await settle();
  assert.equal(ports.length, 1);
  ports[0].ask({ json: '{"id":1}' });
  await settle();
  events.pagehide({ isTrusted: true });
  events.pageshow({ isTrusted: true });
  await new Promise((resolve) => setImmediate(resolve));
  ports[0].ask({ json: '{"id":2}' });
  ports[1].ask({ json: '{"id":3}' });
  await settle();
  assert.deepEqual(
    ports.map((p) => p.replies),
    [['{"id":1}'], ['{"id":3}']],
  );
});

test("a late handshake cannot reconnect a departed comparison page", async () => {
  let accept;
  const { events, ports } = comparison(
    () =>
      new Promise((resolve) => {
        accept = resolve;
      }),
  );
  events.pageshow({ isTrusted: true });
  events.pagehide({ isTrusted: true });
  accept(true);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(ports.length, 0);
  assert.equal(JSON.parse(source("manifest.json")).incognito, "not_allowed");
});
test("only a top page can ask, and only the document it names answers", async () => {
  const calls = [], relayed = [];
  let loaded = false;
  const { ask, navigate, commit } = background(relayed, async (tab, script) => {
    calls.push([tab, script.frameId, script.file ?? "ask"]);
    assert.equal(script.allFrames, undefined);
    if (script.file) {
      loaded = true;
      return [];
    }
    if (!loaded) return [0];
    // Run the question the way the frame would.
    const named = (id) => ({
      getDocumentId: () => id,
      getFrameId: () => 12,
    });
    return [
      vm.runInNewContext(script.code, {
        window: {},
        document: {},
        browser: { runtime: named("doc-9") },
        mellowTarget: (doc, probe, guide, memory) => {
          assert.equal(memory.frames, true);
          return { id: probe.id, result: { Ok: {} } };
        },
      }),
    ];
  });
  const message = {
    type: "compare-frame",
    probe: { id: 5, frame: [{ id: 1 }] },
    frameId: 9,
    documentId: "doc-9",
  };
  for (const other of [
    { ...sender, id: "other" },
    { ...sender, frameId: 3 },
    { ...sender, tab: { id: 7, incognito: true } },
  ])
    assert.equal(ask(message, other), undefined);
  assert.equal(ask({ ...message, probe: null }, sender), undefined);
  assert.equal(ask({ ...message, frameId: 0 }, sender), undefined);
  assert.equal(ask({ ...message, documentId: null }, sender), undefined);
  assert.deepEqual(calls, []);
  assert.equal((await ask(message, sender)).reply.id, 5);
  // The script is loaded for the first question only.
  assert.deepEqual(calls, [[7, 9, "ask"], [7, 9, "target.js"], [7, 9, "ask"]]);
  // Another document took its place.
  assert.equal(await ask({ ...message, documentId: "doc-8" }, sender), null);
  // The page around it hears that the frame moves, before and after.
  relayed.length = 0;
  navigate({ ...nav, frameId: 9 });
  commit({ ...nav, frameId: 9, documentId: "doc-10" });
  navigate({ ...nav, frameId: 4 });
  assert.deepEqual(relayed, [
    [7, { type: "compare-moved", frameId: 9 }, { frameId: 0 }],
    [7, { type: "compare-moved", frameId: 9 }, { frameId: 0 }],
  ]);
});

test("a frame gets a number for its document, and loses it with that document", async () => {
  const element = {};
  let inside = { frameId: 9, documentId: "a" };
  const sent = [];
  const pair = comparison(async () => true, true, {
    place: () => inside,
    target: (probe, memory) => {
      if (probe.frame?.length) assert.fail("the page answered for a frame");
      memory.frame = element;
      return { id: probe.id, frame: { id: 0 } };
    },
    send: async (message) => {
      sent.push(message);
      return { reply: { id: message.probe.id, result: { Ok: {} } }, frame: null };
    },
  });
  await settle();
  const [port] = pair.ports;
  const ask = async (probe) => {
    port.ask({ json: JSON.stringify(probe) });
    await settle();
    return JSON.parse(port.replies.at(-1));
  };
  assert.equal((await ask({ id: 1 })).frame.id, 1);
  assert.equal((await ask({ id: 2 })).frame.id, 1);
  assert.ok((await ask({ id: 3, frame: [{ id: 1 }] })).result.Ok);
  assert.deepEqual([sent[0].frameId, sent[0].documentId], [9, "a"]);
  inside = { frameId: 9, documentId: "b" };
  assert.equal((await ask({ id: 4 })).frame.id, 2);
  assert.equal((await ask({ id: 5, frame: [{ id: 7 }] })).result.Err, "Page");
  assert.equal(sent.length, 1);
  port.replies.length = 0;
  pair.events.message({ type: "compare-moved", frameId: 9 });
  assert.deepEqual(port.replies.map(JSON.parse), [{ moved: 1 }, { moved: 2 }]);
  // Without the name of the document, it is nobody's.
  inside = { frameId: 9, documentId: null };
  assert.equal((await ask({ id: 6 })).result.Err, "Page");
});

test("WebView listens only in a live comparison world", () => {
  function frame(top = true, url = "https://test.invalid/", target = null) {
    const events = {},
      out = [];
    const window = {
      addEventListener(name, fn) {
        events[name] = fn;
      },
    };
    window.parent = {};
    window.top = top ? window : window.parent;
    const mellowChecks = { postMessage: (s) => out.push(s) };
    const document = { URL: url };
    vm.runInNewContext(source("webview.js"), {
      window,
      document,
      mellowChecks,
      crypto: { getRandomValues: (list) => list.fill(171) },
      mellowTarget(doc, q, guide, memory) {
        assert.equal(doc, document);
        assert.equal(memory.frames, true);
        return target ? target(q, memory) : { id: q.id };
      },
    });
    return { events, out, mellowChecks, window };
  }
  assert.deepEqual(frame(false, "data:text/plain,foo").events, {});
  assert.deepEqual(frame(true, "data:text/plain,foo").events, {});
  assert.deepEqual(frame(true, "about:blank").events, {});
  const { events, out, mellowChecks } = frame();
  const ask = () => mellowChecks.onmessage({ data: '{"id":4294967295}' });
  const answer = '{"id":4294967295}';
  // It answers from the start, and the first pageshow changes nothing.
  assert.deepEqual(out, ["ready"]);
  events.pageshow({ isTrusted: true });
  ask();
  events.pagehide({ isTrusted: true });
  ask();
  events.pageshow({ isTrusted: true });
  ask();
  assert.deepEqual(out, ["ready", answer, "gone", "ready", answer]);

  // The word for a frame goes through its element, past the page inside.
  const words = [];
  const inner = { postMessage: (word, to) => words.push([word, to]) };
  const outer = frame(true, "https://test.invalid/", (q, memory) => {
    memory.frame = { contentWindow: inner };
    return { id: q.id, frame: { id: 0 } };
  });
  outer.mellowChecks.onmessage({ data: '{"id":4}' });
  const { hello } = JSON.parse(outer.out.at(-1));
  assert.deepEqual(words, [["mellow:" + hello, "*"]]);
  const child = frame(false, "about:srcdoc");
  assert.deepEqual(child.out, ["frame"]);
  let stopped = 0;
  const word = (more) =>
    child.events.message({
      isTrusted: true,
      source: child.window.parent,
      data: words[0][0],
      stopImmediatePropagation: () => stopped++,
      ...more,
    });
  // Another frame can't pass the word on, and neither can a script.
  word({ source: {} });
  word({ isTrusted: false });
  word({ data: "hello" });
  assert.deepEqual(child.out, ["frame"]);
  word({});
  assert.equal(stopped, 1);
  assert.deepEqual(JSON.parse(child.out.at(-1)), { hello });
});
