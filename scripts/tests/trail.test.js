const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const source = fs.readFileSync(
  path.resolve(__dirname, "../../crates/lab/src/trial/compare.js"),
  "utf8",
);

function pane(gecko) {
  function element() {
    return {
      addEventListener(name, callback) {
        this[name] = callback;
      },
      removeAttribute(name) {
        delete this[name];
      },
      setAttribute(name, value) {
        this[name] = value;
      },
    };
  }
  const ui = {};
  const view = element();
  const trail = element();
  ui.trail = trail;
  trail.scrollTop = 0;
  trail.clientHeight = 176;
  const rows = Array.from({ length: 12 }, (_, i) => {
    const row = element();
    const start = i * 40 + (gecko ? Math.min(i, 5) * 24 : 0);
    row.getBoundingClientRect = () => {
      const top = 60 + start - trail.scrollTop;
      return { top, bottom: top + (gecko && i < 5 ? 64 : 40) };
    };
    return row;
  });
  const marked = () => rows.filter((row) => row["aria-current"] === "location");
  trail.querySelector = () => marked()[0] || null;
  trail.children = rows;
  trail.scrollHeight = gecko ? 600 : 480;
  trail.getBoundingClientRect = () => ({ top: 60, height: trail.clientHeight });
  vm.runInNewContext(source, {
    window: view,
    navigator: { userAgent: gecko ? "Test Gecko/1" : "Test" },
    document: {
      getElementById: (name) => (ui[name] ??= element()),
      body: { classList: { toggle() {} } },
    },
  });
  return { trail, ui, view, rows, marked };
}

test("the trail marks one matching stop at different percentages", () => {
  const a = pane(false);
  const b = pane(true);
  for (const [page, offset] of [[a, 171], [b, 291]]) {
    page.trail.scrollTop = offset;
    page.trail.scroll();
    assert.deepEqual(page.marked(), [page.rows[6]]);
    page.trail.clientHeight = 88;
    page.view.resize();
    assert.deepEqual(page.marked(), [page.rows[5]]);
  }
  assert.notEqual(a.ui.distance.textContent, b.ui.distance.textContent);
});
