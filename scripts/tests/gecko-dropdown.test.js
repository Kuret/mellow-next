"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");
const source = fs.readFileSync(
  path.resolve(__dirname, "../../helpers/gecko/dropdown.js"),
  "utf8",
);

function setup(owned) {
  const target = { browsingContext: { fullZoom: 2.5 } };
  const win = {
    browsingContext: { fullZoom: 2 },
    gBrowser: { selectedBrowser: target },
  };
  const menu = { ownerDocument: { defaultView: win } };
  const helper = {
    populate(list, items, styles, index, zoom, custom) {
      assert.equal(this, helper);
      assert.equal(list, menu);
      assert.equal(custom, true);
      return zoom;
    },
    open(browser, list, rect, touch, actor) {
      assert.equal(this, helper);
      assert.equal(browser, target);
      assert.equal(list, menu);
      assert.equal(touch, false);
      assert.equal(actor, "select");
      return rect;
    },
  };
  const install = vm.runInNewContext(source + "\ninstallDropdownScale", {
    ChromeUtils: {
      importESModule: () => ({ SelectParentHelper: helper }),
    },
  });
  install(new Map(owned ? [[target, {}]] : []));
  return {
    win,
    open: (rect) => helper.open(target, menu, rect, false, "select"),
    fonts: (zoom) => helper.populate(menu, [], [], 1, zoom, true),
  };
}

test("a popup uses monitor density once and retains the page zoom on updates", () => {
  const popup = setup(true);
  const rect = { left: 48, top: 128, width: 448, height: 80 };
  const shown = popup.open(rect);
  assert.deepEqual({ ...shown }, { left: 24, top: 64, width: 224, height: 40 });
  const first = popup.fonts(2.5);
  assert.equal(first, 1.25);
  assert.equal(popup.fonts(first), 1.25);
  popup.win.browsingContext.fullZoom = 1;
  assert.equal(popup.open(rect), rect);
  assert.equal(rect.width, 448);
});

test("leave non-page popup geometry and fonts untouched", () => {
  const popup = setup(false);
  const rect = { left: 48, top: 128, width: 448, height: 80 };
  assert.equal(popup.open(rect), rect);
  assert.equal(popup.fonts(2.5), 2.5);
});
