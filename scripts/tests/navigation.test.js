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

function background() {
  const events = {};
  const register = (name) => ({
    addListener(fn) {
      events[name] = fn;
    },
  });
  const browser = {
    runtime: { id: "local", onMessage: register("ask") },
    tabs: { onRemoved: register("close") },
    webNavigation: { onCommitted: register("commit") },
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

test("form -> next -> Back and normal -> form -> Back follow visit history entries", async () => {
  const { start, response, complete, commit, ask } = background();
  let seq = 0;
  async function load({
    url = nav.url,
    entry,
    transitionType = "link",
    transitionQualifiers,
    method = "GET",
    redirectFrom,
  }) {
    const requestId = "req-" + ++seq;
    const documentId = "doc-" + seq;
    if (redirectFrom) {
      start({ ...nav, requestId, url: redirectFrom, method });
      start({ ...nav, requestId, url, method: "GET" });
      response({ ...nav, requestId, url, method: "GET" });
      complete({ ...nav, requestId, url, method: "GET" });
    } else {
      start({ ...nav, requestId, url, method });
      response({ ...nav, requestId, url, method });
      complete({ ...nav, requestId, url, method });
    }
    commit({
      ...nav,
      url,
      documentId,
      transitionType,
      transitionQualifiers,
    });
    const ok = await ask(
      { type: "method", entry },
      { ...sender, documentId, url },
    );
    return { ok, documentId };
  }

  // Normal visit -> form POST redirect -> Back to normal visit -> Forward to form receipt
  const normal = await load({ url: "https://one.test/entry", entry: "e-entry" });
  assert.equal(normal.ok, true);
  const receipt = await load({
    url: "https://one.test/receipt",
    entry: "e-receipt",
    method: "POST",
    redirectFrom: "https://one.test/send",
    transitionType: "form_submit",
    transitionQualifiers: ["server_redirect"],
  });
  assert.equal(receipt.ok, false);
  const backToNormal = await load({
    url: "https://one.test/entry",
    entry: "e-entry",
    transitionQualifiers: ["forward_back"],
  });
  assert.equal(backToNormal.ok, true);
  // Same-document icon check still succeeds on a verified Back document.
  assert.equal(
    await ask("icon", {
      ...sender,
      documentId: backToNormal.documentId,
      url: "https://one.test/entry",
    }),
    true,
  );
  const forwardToReceipt = await load({
    url: "https://one.test/receipt",
    entry: "e-receipt",
    transitionQualifiers: ["forward_back"],
  });
  assert.equal(forwardToReceipt.ok, false);

  // Form receipt -> normal next -> Back to form receipt -> reload form receipt
  const next = await load({ url: "https://one.test/next", entry: "e-next" });
  assert.equal(next.ok, true);
  const backToReceipt = await load({
    url: "https://one.test/receipt",
    entry: "e-receipt",
    transitionQualifiers: ["forward_back"],
  });
  assert.equal(backToReceipt.ok, false);
  assert.equal(
    await ask("icon", {
      ...sender,
      documentId: backToReceipt.documentId,
      url: "https://one.test/receipt",
    }),
    false,
  );
  const reloadReceipt = await load({
    url: "https://one.test/receipt",
    entry: "e-receipt",
    transitionType: "reload",
  });
  assert.equal(reloadReceipt.ok, false);
  // Even without a forward_back qualifier, reusing a known local entry stays local.
  const unmarkedReturn = await load({
    url: "https://one.test/receipt",
    entry: "e-receipt",
    transitionType: "link",
  });
  assert.equal(unmarkedReturn.ok, false);
});

test("a separate normal visit to the same URL syncs while Back to the form visit stays local", async () => {
  const { start, response, complete, commit, ask } = background();
  let seq = 0;
  async function load(url, entry, options = {}) {
    const requestId = "same-" + ++seq;
    const documentId = "doc-same-" + seq;
    if (options.postFrom) {
      start({ ...nav, requestId, url: options.postFrom, method: "POST" });
      start({ ...nav, requestId, url, method: "GET" });
      response({ ...nav, requestId, url, method: "GET" });
      complete({ ...nav, requestId, url, method: "GET" });
    } else {
      const method = options.method ?? "GET";
      start({ ...nav, requestId, url, method });
      response({ ...nav, requestId, url, method });
      complete({ ...nav, requestId, url, method });
    }
    commit({
      ...nav,
      url,
      documentId,
      transitionType: options.transitionType ?? "link",
      transitionQualifiers: options.transitionQualifiers,
    });
    return ask({ type: "method", entry }, { ...sender, documentId, url });
  }

  const receipt = "https://one.test/receipt";
  assert.equal(
    await load(receipt, "e-form", {
      postFrom: "https://one.test/submit",
      transitionType: "form_submit",
      transitionQualifiers: ["server_redirect"],
    }),
    false,
  );
  assert.equal(
    await load(receipt, "e-form", { transitionType: "reload" }),
    false,
  );
  // A distinct normal link visit to the exact same URL gets a fresh entry ID and syncs.
  assert.equal(await load(receipt, "e-normal"), true);
  assert.equal(
    await load(receipt, "e-normal", { transitionType: "reload" }),
    true,
  );
  // Back to the original form entry at the same URL stays local.
  assert.equal(
    await load(receipt, "e-form", { transitionQualifiers: ["forward_back"] }),
    false,
  );
  // Forward back to the normal visit at the same URL syncs.
  assert.equal(
    await load(receipt, "e-normal", { transitionQualifiers: ["forward_back"] }),
    true,
  );
  // A direct POST (no redirect) followed by a POST reload does not block a later GET link.
  assert.equal(
    await load(receipt, "e-direct-post", {
      method: "POST",
      transitionType: "form_submit",
    }),
    false,
  );
  assert.equal(
    await load(receipt, "e-direct-post", {
      method: "POST",
      transitionType: "reload",
    }),
    false,
  );
  assert.equal(await load(receipt, "e-after-post"), true);
});

test("reloads stay bound to the visited entry even after a bfcache restore", async () => {
  const { start, response, commit, ask } = background();
  let seq = 0;
  async function load(url, entry, options = {}) {
    const requestId = "bf-" + ++seq;
    const documentId = "doc-bf-" + seq;
    const method = options.method ?? "GET";
    start({ ...nav, requestId, url, method });
    response({ ...nav, requestId, url, method });
    commit({
      ...nav,
      url,
      documentId,
      transitionType: options.transitionType ?? "link",
      transitionQualifiers: options.transitionQualifiers,
    });
    return ask({ type: "method", entry }, { ...sender, documentId, url });
  }

  // Normal -> Form -> Normal; bfcache Back to Form does not fire onCommitted,
  // so committed still points to the verified Normal page when Form reloads.
  assert.equal(await load("https://one.test/home", "e-home"), true);
  assert.equal(
    await load("https://one.test/receipt", "e-form", {
      method: "POST",
      transitionType: "form_submit",
    }),
    false,
  );
  assert.equal(await load("https://one.test/next", "e-next"), true);
  assert.equal(
    await load("https://one.test/receipt", "e-form", {
      transitionType: "reload",
    }),
    false,
  );
  // Conversely, bfcache Back to Home leaves committed on Form, yet reloading Home syncs.
  assert.equal(
    await load("https://one.test/home", "e-home", {
      transitionType: "reload",
    }),
    true,
  );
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

test("absent history entry data allows fresh normal links while keeping reload and Back local", async () => {
  const { start, response, commit, ask } = background();
  let seq = 0;
  async function load(message, options = {}) {
    const requestId = "absent-" + ++seq;
    const documentId = "doc-absent-" + seq;
    start({ ...nav, requestId });
    response({ ...nav, requestId });
    commit({
      ...nav,
      documentId,
      transitionType: options.transitionType ?? "link",
      transitionQualifiers: options.transitionQualifiers,
    });
    return { ok: await ask(message, { ...sender, documentId }), documentId };
  }

  for (const message of [{ type: "method" }, { type: "method", entry: null }, { type: "method", entry: "" }]) {
    assert.equal((await load(message)).ok, true);
    assert.equal((await load(message, { transitionType: "reload" })).ok, false);
    assert.equal(
      (await load(message, { transitionQualifiers: ["forward_back"] })).ok,
      false,
    );
  }
  // Even after a verified visit with a real entry ID, reload/Back without entry data stays local.
  assert.equal((await load({ type: "method", entry: "e-real" })).ok, true);
  assert.equal(
    (await load({ type: "method", entry: null }, { transitionType: "reload" })).ok,
    false,
  );
  assert.equal(
    (await load({ type: "method", entry: null }, { transitionQualifiers: ["forward_back"] })).ok,
    false,
  );
  // Once document.js verifies a reload with its entry ID, the icon check can use the result.
  const verifiedReload = await load(
    { type: "method", entry: "e-real" },
    { transitionType: "reload" },
  );
  assert.equal(verifiedReload.ok, true);
  assert.equal(
    await ask("icon", { ...sender, documentId: verifiedReload.documentId }),
    true,
  );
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
  const { start, response, commit, ask, close } = background();
  let seq = 0;
  async function load(tabId, entry, options = {}) {
    const requestId = "bound-" + ++seq;
    const documentId = "doc-bound-" + seq;
    const method = options.method ?? "GET";
    start({ ...nav, tabId, requestId, method });
    response({ ...nav, tabId, requestId, method });
    commit({
      ...nav,
      tabId,
      documentId,
      transitionType: options.transitionType ?? "link",
      transitionQualifiers: options.transitionQualifiers,
    });
    return ask(
      { type: "method", entry },
      { ...sender, tab: { id: tabId }, documentId },
    );
  }

  // Record 70 verified entries in tab 7 (limit is 64).
  for (let i = 0; i < 70; ++i) {
    assert.equal(await load(7, "v-" + i), true);
  }
  // Oldest evicted verified entry fails closed on Back and reload; recent ones still sync.
  assert.equal(
    await load(7, "v-0", { transitionQualifiers: ["forward_back"] }),
    false,
  );
  assert.equal(await load(7, "v-0", { transitionType: "reload" }), false);
  assert.equal(
    await load(7, "v-69", { transitionQualifiers: ["forward_back"] }),
    true,
  );
  assert.equal(await load(7, "v-69", { transitionType: "reload" }), true);

  // Record 70 local entries in tab 7; oldest local entry still fails closed on Back and reload.
  for (let i = 0; i < 70; ++i) {
    assert.equal(
      await load(7, "l-" + i, {
        transitionType: "form_submit",
        transitionQualifiers: ["server_redirect"],
      }),
      false,
    );
  }
  assert.equal(
    await load(7, "l-0", { transitionQualifiers: ["forward_back"] }),
    false,
  );
  assert.equal(await load(7, "l-0", { transitionType: "reload" }), false);

  // A non-HTTP commit clears committed without breaking verified history on Back.
  commit({ ...nav, tabId: 7, url: "about:blank", documentId: "doc-blank" });
  assert.equal(
    await load(7, "v-69", { transitionQualifiers: ["forward_back"] }),
    true,
  );

  // Tab 8 has independent state; closing tab 7 clears only tab 7.
  assert.equal(await load(8, "tab8-v"), true);
  close(7);
  assert.equal(await load(7, "v-69", { transitionType: "reload" }), false);
  assert.equal(
    await load(7, "v-69", { transitionQualifiers: ["forward_back"] }),
    false,
  );
  assert.equal(await load(8, "tab8-v", { transitionType: "reload" }), true);
});

test("address rewrites preserve visit proof only for verified unedited documents", async () => {
  const bg = background();
  let seq = 0;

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

  function commitLoad({
    url,
    transitionType = "link",
    transitionQualifiers,
    method = "GET",
  }) {
    const requestId = "rw-" + ++seq;
    const documentId = "doc-rw-" + seq;
    bg.start({ ...nav, requestId, url, method });
    bg.response({ ...nav, requestId, url, method });
    bg.commit({
      ...nav,
      url,
      documentId,
      transitionType,
      transitionQualifiers,
    });
    return documentId;
  }

  // Verified normal GET -> pushState rewrite -> reload and Back both sync.
  const startDoc = commitLoad({ url: "https://one.test/start" });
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

  const reloadStep2 = commitLoad({
    url: "https://one.test/step-2",
    transitionType: "reload",
  });
  assert.equal(
    await bg.ask(
      { type: "method", entry: "e-step-2" },
      { ...sender, documentId: reloadStep2, url: "https://one.test/step-2" },
    ),
    true,
  );
  const backStep2 = commitLoad({
    url: "https://one.test/step-2",
    transitionQualifiers: ["forward_back"],
  });
  assert.equal(
    await bg.ask(
      { type: "method", entry: "e-step-2" },
      { ...sender, documentId: backStep2, url: "https://one.test/step-2" },
    ),
    true,
  );
  for (const denied of ["e-draft", "e-evil-origin", "e-stale", "x".repeat(200)]) {
    const docId = commitLoad({
      url: "https://one.test/draft",
      transitionType: "reload",
    });
    assert.equal(
      await bg.ask(
        { type: "method", entry: denied },
        { ...sender, documentId: docId, url: "https://one.test/draft" },
      ),
      false,
    );
  }

  // replaceState before the method reply resolves still registers the rewritten entry.
  const cleanDoc = commitLoad({ url: "https://one.test/clean?utm=1" });
  mountDocument({
    documentId: cleanDoc,
    url: "https://one.test/clean?utm=1",
    entryId: "e-utm",
    beforeResolve: ({ rewrite }) =>
      rewrite("https://one.test/clean", "e-clean"),
  });
  await flush();
  const reloadClean = commitLoad({
    url: "https://one.test/clean",
    transitionType: "reload",
  });
  assert.equal(
    await bg.ask(
      { type: "method", entry: "e-clean" },
      { ...sender, documentId: reloadClean, url: "https://one.test/clean" },
    ),
    true,
  );

  // Form receipt -> pushState("/review") -> reload and next -> Back both stay local.
  const formDoc = commitLoad({
    url: "https://one.test/receipt",
    transitionType: "form_submit",
    transitionQualifiers: ["server_redirect"],
  });
  const receiptPage = mountDocument({
    documentId: formDoc,
    url: "https://one.test/receipt",
    entryId: "e-receipt",
  });
  await flush();
  assert.deepEqual(receiptPage.nativeEvents, []);
  receiptPage.rewrite("https://one.test/review", "e-review");
  await flush();
  // Even a synthetic entry message from an unverified document is rejected.
  bg.ask(
    { type: "entry", entry: "e-review" },
    { ...sender, documentId: formDoc, url: "https://one.test/review" },
  );
  const reloadReview = commitLoad({
    url: "https://one.test/review",
    transitionType: "reload",
  });
  assert.equal(
    await bg.ask(
      { type: "method", entry: "e-review" },
      { ...sender, documentId: reloadReview, url: "https://one.test/review" },
    ),
    false,
  );
  const nextDoc = commitLoad({ url: "https://one.test/next" });
  assert.equal(
    await bg.ask(
      { type: "method", entry: "e-next" },
      { ...sender, documentId: nextDoc, url: "https://one.test/next" },
    ),
    true,
  );
  const backReview = commitLoad({
    url: "https://one.test/review",
    transitionQualifiers: ["forward_back"],
  });
  assert.equal(
    await bg.ask(
      { type: "method", entry: "e-review" },
      { ...sender, documentId: backReview, url: "https://one.test/review" },
    ),
    false,
  );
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
function comparison(allow, top = true) {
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
  const mellowTarget = (page, input) => {
    assert.equal(page, doc);
    return input.id;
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
  events.pageshow({ isTrusted: false });
  assert.equal(ports.length, 0);
  events.pageshow({ isTrusted: true });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(ports.length, 1);
  ports[0].ask({ json: '{"id":1}' });
  events.pagehide({ isTrusted: true });
  events.pageshow({ isTrusted: true });
  await new Promise((resolve) => setImmediate(resolve));
  ports[0].ask({ json: '{"id":2}' });
  ports[1].ask({ json: '{"id":3}' });
  assert.deepEqual(
    ports.map((p) => p.replies),
    [["1"], ["3"]],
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
test("WebView listens only in a live top-level comparison world", () => {
  function frame(top = true, url = "https://test.invalid/") {
    const events = {},
      out = [];
    const window = {
      addEventListener(name, fn) {
        events[name] = fn;
      },
    };
    window.top = top ? window : {};
    const mellowChecks = { postMessage: (s) => out.push(s) };
    const document = { URL: url };
    vm.runInNewContext(source("webview.js"), {
      window,
      document,
      mellowChecks,
      mellowTarget(doc, q) {
        assert.equal(doc, document);
        return q.id;
      },
    });
    return { events, out, mellowChecks };
  }
  assert.deepEqual(frame(false).events, {});
  assert.deepEqual(frame(true, "data:text/plain,foo").events, {});
  const { events, out, mellowChecks } = frame();
  const ask = () => mellowChecks.onmessage({ data: '{"id":4294967295}' });
  events.pageshow({ isTrusted: false });
  ask();
  assert.deepEqual(out, []);
  events.pageshow({ isTrusted: true });
  ask();
  events.pagehide({ isTrusted: true });
  ask();
  events.pageshow({ isTrusted: true });
  ask();
  assert.deepEqual(out, ["ready", "4294967295", "gone", "ready", "4294967295"]);
});
