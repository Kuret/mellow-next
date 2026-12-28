"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");
const source = fs.readFileSync(path.resolve(__dirname, "../../crates/lab/src/trial/field.js"), "utf8");

function tab(store, marker) {
  const ui = {cookie: {dataset: {}}, storage: {dataset: {}}, save: {}, clear: {}, unavailable: {}};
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

test("the field page reads both markers from the current store on every visit", () => {
  const shared = {};
  const other = {};
  const one = tab(shared, [0, 255, 18]);
  const two = tab(shared, [18, 19, 20]);
  const isolated = tab(other, [34, 238, 204]);
  one.ui.save.onclick();
  two.events.storage();
  assert.equal(two.ui.cookie.textContent, "Cookie · 00FF12");
  assert.equal(two.ui.storage.textContent, "Local storage · 00FF12");
  isolated.events.focus();
  assert.equal(isolated.ui.cookie.dataset.state, "waiting");
  isolated.ui.save.onclick();
  assert.equal(isolated.ui.cookie.textContent, "Cookie · 22EECC");
  one.events.pageshow();
  assert.equal(one.ui.storage.textContent, "Local storage · 00FF12");
  one.ui.clear.onclick();
  two.events.storage();
  assert.equal(two.ui.storage.dataset.state, "waiting");
  assert.equal(two.ui.cookie.dataset.state, "waiting");
  isolated.events.pageshow();
  assert.equal(isolated.ui.storage.textContent, "Local storage · 22EECC");
});

test("unrelated and invalid values are never displayed as saved markers", () => {
  const {ui} = tab({cookie: "__Secure-mellow-field=other", "mellow.field.marker": "a page title"});
  assert.equal(ui.cookie.textContent, "Cookie missing");
  assert.equal(ui.storage.textContent, "Local storage missing");
});
