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
  assert.equal(await ask("method", sender), false);
  start(nav);
  assert.equal(await ask("method", sender), false);
  response(nav);
  assert.equal(
    await ask("method", { ...sender, url: nav.url + "#part" }),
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
    assert.ok(!(await ask("method", { ...sender, ...other })));
  }
  assert.ok(!(await ask("write", sender)));
  error({ ...nav, requestId: "stale" });
  assert.ok(await ask("method", sender));
  error(nav);
  assert.ok(!(await ask("method", sender)));
  start(nav);
  response(nav);
  close(7);
  assert.ok(!(await ask("method", sender)));
});

test("a redirected POST stays local until a separate GET", async () => {
  const { start, response, ask } = background();
  start({ ...nav, method: "POST" });
  assert.equal(await ask("method", sender), false);
  start(nav);
  response(nav);
  assert.equal(await ask("method", sender), false);
  start({ ...nav, requestId: "next" });
  response({ ...nav, requestId: "next" });
  assert.equal(await ask("method", sender), true);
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
  const result = ask("method", { ...sender, documentId: "local" });
  start(nav);
  response(nav);
  assert.equal(await result, false);
  const resend = { ...sender, documentId: "other-visit" };
  commit({ ...nav, documentId: resend.documentId, transitionType: "link" });
  assert.equal(await ask("method", resend), false);
  const next = { ...nav, url: "https://two.test/other", requestId: "other" };
  commit({ ...next, documentId: "other", transitionType: "link" });
  const proof = ask("method", { ...sender, documentId: "other", url: next.url });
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
  const proof = ask("method", { ...sender, documentId: "other", url: next.url });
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
  assert.equal(await ask("method", sender), false);
  start(next);
  response(nav);
  assert.equal(await ask("method", sender), false);
  response(next);
  complete(next);
  assert.equal(await ask("method", sender), true);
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
    assert.equal(await ask("method", sender), false);
    close(nav.tabId);
    commit({ ...nav, documentId: sender.documentId });
  }
  response(nav);
  assert.equal(await ask("method", sender), false);
});

test("a document can ask before its final redirect reaches the extension", async () => {
  const { start, response, ask } = background();
  start({ ...nav, url: "https://two.test/redirect" });
  const result = ask("method", sender);
  start(nav);
  response(nav);
  assert.equal(await result, true);
  assert.equal(
    await ask("method", { ...sender, documentId: "next-document" }),
    false,
  );
});

test("a committed document can arrive before any network callbacks", async () => {
  const { start, response, ask } = background();
  const result = ask("method", sender);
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
  assert.equal(await ask("method", sender), false);
});

test("a stale document cannot claim a later GET once another page commits", async () => {
  const { start, response, ask, commit } = background();
  const result = ask("method", sender);
  commit({ ...nav, documentId: "second" });
  start(nav);
  response(nav);
  assert.equal(await result, false);
  assert.equal(await ask("method", { ...sender, documentId: "second" }), true);
});

test("a late method reply cannot borrow a later GET to the same URL", async () => {
  const { start, response, commit, ask } = background();
  start(nav);
  const result = ask("method", sender);
  const next = { ...nav, requestId: "next" };
  start(next);
  response(next);
  assert.equal(await result, false);
  commit({ ...next, documentId: "next-document" });
  assert.equal(
    await ask("method", { ...sender, documentId: "next-document" }),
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
  assert.equal(await ask("method", sender), true);
  for (let n = 0; n < 100; ++n) {
    start({ ...nav, requestId: "pending" + n, method: "POST" });
  }
  start(nav);
  response(nav);
  assert.equal(await ask("method", sender), false);
  const other = { ...nav, tabId: 8 };
  start(other);
  response(other);
  commit({ ...other, documentId: sender.documentId });
  assert.equal(await ask("method", { ...sender, tab: { id: 8 } }), true);
  close(nav.tabId);
  commit({ ...nav, documentId: sender.documentId });
  start(nav);
  response(nav);
  assert.equal(await ask("method", sender), true);
});

test("the content script only reports a method or a trusted edit", async () => {
  const sent = [];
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
      sendMessage: async () => true,
    },
  };
  vm.runInNewContext(source("document.js"), { browser, window });
  await new Promise((resolve) => setImmediate(resolve));
  events.input({ isTrusted: false, value: "sensitive" });
  events.input({ isTrusted: true, value: "sensitive" });
  events.change({ isTrusted: true });
  assert.deepEqual(sent, [
    ["mellow_navigation", "get"],
    ["mellow_navigation", "edited"],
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
      sendMessage: async () => options.get ?? true,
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
