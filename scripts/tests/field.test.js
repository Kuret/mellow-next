"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");
const source = fs.readFileSync(path.resolve(__dirname, "../../crates/lab/src/trial/field.js"), "utf8");

function tab(store, marker, api = {}) {
  const track = () => ({paused: false, pause() { this.paused = true; }});
  const ui = {low: track(), high: track(), "tone-info": {}, cookie: {dataset: {}}, storage: {dataset: {}},
    database: {dataset: {}}, cache: {dataset: {}}, worker: {dataset: {}}, save: {}, clear: {}, unavailable: {}};
  const events = {};
  const register = (name, action) => { events[name] = action; };
  const document = {
    addEventListener: register,
    getElementById(id) { return ui[id]; },
    querySelector() { return {}; },
    createElement() { return {getContext() { return null; }}; },
    get cookie() { return "other=ignore; " + (store.cookie ?? ""); },
    set cookie(raw) {
      assert.match(raw, /; Secure; SameSite=Strict; Path=\/field-check; Max-Age=(?:43200|0)$/);
      store.cookie = raw.endsWith("=0") ? "" : raw.split(";")[0];
    }
  };
  vm.runInNewContext(source, {
    URL: class extends URL { static createObjectURL() { return "blob:test"; } },
    Response, Blob, location: {href: "https://desk.example/field-check"}, ...api,
    document, window: {addEventListener: register},
    crypto: {getRandomValues() { return marker; }},
    localStorage: {
      getItem(key) { return store[key]; },
      setItem(key, value) { store[key] = value; },
      removeItem(key) { delete store[key]; },
    },
  });
  return {ui, events};
}

test("the field page reads both markers from the current store on every visit", async () => {
  const shared = {};
  const other = {};
  const one = tab(shared, [0, 255, 18]);
  const two = tab(shared, [18, 19, 20]);
  const isolated = tab(other, [34, 238, 204]);
  await one.ui.save.onclick();
  await two.events.storage();
  assert.equal(two.ui.cookie.textContent, "Cookie · 00FF12");
  assert.equal(two.ui.storage.textContent, "Local storage · 00FF12");
  await isolated.events.focus();
  assert.equal(isolated.ui.cookie.dataset.state, "waiting");
  await isolated.ui.save.onclick();
  assert.equal(isolated.ui.cookie.textContent, "Cookie · 22EECC");
  await one.events.pageshow();
  assert.equal(one.ui.storage.textContent, "Local storage · 00FF12");
  await one.ui.clear.onclick();
  await two.events.storage();
  assert.equal(two.ui.storage.dataset.state, "waiting");
  assert.equal(two.ui.cookie.dataset.state, "waiting");
  await isolated.events.pageshow();
  assert.equal(isolated.ui.storage.textContent, "Local storage · 22EECC");
});

test("unrelated and invalid values are never displayed as saved markers", async () => {
  const {ui, events} = tab({cookie: "__Secure-mellow-field=other", "mellow.field.marker": "a page title"});
  await events.pageshow();
  assert.equal(ui.cookie.textContent, "Cookie missing");
  assert.equal(ui.storage.textContent, "Local storage missing");
});
test("storage restrictions apply independently and test markers can be removed", async () => {
  const local = {};
  const registrations = new Map();
  const records = new Map();
  const api = {
    caches: {
      async open(name) {
        return {async put(url, response) {
          records.set(name + url, await response.text());
        }};
      },
      async match(url, {cacheName}) {
        const value = records.get(cacheName + url);
        return value ? new Response(value) : undefined;
      },
      async delete(name) {
        assert.equal(name, "mellow.field.marker");
        records.delete(name + "/storage-check/marker");
      },
    },
    navigator: {serviceWorker: {
      async register(path) {
        assert.equal(path, "/storage-check/worker.js");
        const scope = "https://desk.example/storage-check/";
        registrations.set(scope, {scope, unregister: async () => registrations.delete(scope)});
      },
      async getRegistration(scope) { return registrations.get(scope); },
    }},
  };
  const page = tab(local, [0, 3, 10], api);
  const peer = tab(local, [254, 5, 6], api);
  await page.ui.save.onclick();
  await peer.events.focus();
  assert.equal(peer.ui.worker.textContent, "Service worker registered");
  assert.equal(peer.ui.cache.textContent, "Cache storage · 00030A");
  assert.equal(peer.ui.database.textContent, "IndexedDB unavailable");
  await peer.ui.clear.onclick();
  await page.events.storage();
  assert.equal(page.ui.cache.dataset.state, "waiting");
  assert.equal(page.ui.worker.dataset.state, "waiting");
  assert.equal(page.ui.database.dataset.state, "offline");
  assert.equal(records.size, 0);
  assert.equal(registrations.size, 0);
  assert.equal(page.ui.cookie.dataset.state, "waiting");
});

test("late reads cannot replace newer results or remove another worker", async () => {
  let complete;
  let call = 0;
  let removed = false;
  const {ui, events} = tab({}, [0, 3, 4], {
    caches: {
      match() {
        if (call++) return undefined;
        return new Promise(resolve => { complete = resolve; });
      },
      async delete() {},
    },
    navigator: {serviceWorker: {
      async getRegistration() {
        return {scope: "https://desk.example/", unregister: () => { removed = true; }};
      },
    }},
  });
  await ui.clear.onclick();
  complete(new Response("DECAFE"));
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(ui.cache.dataset.state, "waiting");
  assert.equal(ui.worker.dataset.state, "waiting");
  assert.equal(removed, false);
  await events.focus();
  assert.equal(ui.cache.dataset.state, "waiting");
});
test("each native player gets a bounded quiet tone and never starts the other player", async () => {
  const tones = [];
  const {ui, events} = tab({}, [0, 0, 0], {
    URL: class extends URL {
      static createObjectURL(blob) { tones.push(blob); return "blob:" + tones.length; }
    },
  });
  assert.equal(tones.length, 2);
  assert.equal(ui.low.src, "blob:1");
  assert.equal(ui.high.src, "blob:2");
  ui.low.onplay();
  assert.equal(ui.high.paused, true);
  assert.equal(ui.low.paused, false);
  ui.high.onplay();
  assert.equal(ui.low.paused, true);
  ui.high.paused = false;
  events.pagehide();
  assert.equal(ui.high.paused, true);
  for (const [i, tone] of tones.entries()) {
    assert.equal(tone.type, "audio/wav");
    const bytes = Buffer.from(await tone.arrayBuffer());
    assert.equal(bytes.toString("ascii", 0, 4), "RIFF");
    assert.equal(bytes.readUInt32LE(4), bytes.length - 8);
    assert.equal(bytes.toString("ascii", 8, 16), "WAVEfmt ");
    assert.equal(bytes.readUInt16LE(20), 1);
    assert.equal(bytes.readUInt16LE(22), 1);
    assert.equal(bytes.readUInt16LE(34), 16);
    assert.equal(bytes.readUInt32LE(40), bytes.length - 44);
    const rate = bytes.readUInt32LE(24);
    assert.equal(bytes.length - 44, rate * 2 * 20);
    assert.equal(bytes.readInt16LE(44), 0);
    assert.equal(bytes.readInt16LE(bytes.length - 2), 0);
    let crossings = 0;
    for (let j = 0; j < rate; j++) {
      const index = 44 + 2 * (rate + j);
      assert.ok(Math.abs(bytes.readInt16LE(index)) <= 1024);
      if (bytes.readInt16LE(index) <= 0 && bytes.readInt16LE(index + 2) > 0) crossings++;
    }
    assert.equal(crossings, i ? 1000 : 400);
  }
});

test("an unsupported audio API leaves the storage check usable", async () => {
  const {ui} = tab({}, [0, 4, 9], {URL: {}});
  await ui.save.onclick();
  assert.match(ui["tone-info"].textContent, /test tone/);
  assert.equal(ui.storage.textContent, "Local storage · 000409");
});
