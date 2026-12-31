"use strict";
const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const page = fs.readFileSync(
  path.resolve(__dirname, "../../helpers/ladybird/guide-check.html"),
  "utf8",
);
const script = page.match(/<script>([\s\S]+?)<\/script>/)[1];

test("guide reports rounded scroll limits at 200% zoom without masking missed wheels", () => {
  function element() {
    return {
      addEventListener(type, handle) { this[type] = handle; },
      getBoundingClientRect: () => ({ left: 0, top: 0, width: 120, height: 40 }),
      getAttribute: () => "true",
      matches: () => false,
    };
  }
  const list = { ...element(), scrollTop: 0, scrollHeight: 322, clientHeight: 158 };
  const document = {
    images: [{ naturalWidth: 250 }],
    querySelectorAll: tag => tag === "ol" ? [list, element()] : [element(), element()],
    querySelector: element,
  };
  vm.runInNewContext(script, {
    document, innerWidth: 231, innerHeight: 366, window: element(),
    ResizeObserver: class { observe() {} },
  });
  const check = (top, progress, wheels) => {
    list.scrollTop = top;
    list.scroll();
    const report = document.title.split(" ");
    assert.equal(report[0], "Guide");
    assert.equal(Number(report[4]), progress);
    assert.equal(Number(report.at(-1)), wheels);
  };
  check(82, 500, 0);
  check(164.375, 1000, 0);
  list.wheel({ isTrusted: true, deltaY: 720 });
  check(165, 1000, 1);
  check(166, -1, 1);
  check(-0.5, 0, 1);
  check(-2, -1, 1);
  list.scrollHeight = list.clientHeight;
  check(0, -1, 1);
});
