const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const evaluate = new Function(
  "document",
  "probe",
  "guide",
  "return JSON.stringify((" +
    fs.readFileSync(
      path.resolve(__dirname, "../../crates/compare/src/target.js"),
      "utf8",
    ) +
    ")(document,probe,guide));",
);

// Enough of a document to lay out boxes, hit-test them and match the fixed
// selectors. The engine tests cover the same routine in real browsers.
class Element {
  constructor(tag, attrs = {}, children = [], box) {
    this.localName = tag;
    this.attrs = attrs;
    this.children = children.filter((c) => typeof c !== "string");
    this.ownText = children.filter((c) => typeof c === "string").join(" ");
    this.box = box;
    this.style = {};
    this.checked = this.indeterminate = false;
    this.scrollTop = this.scrollLeft = 0;
    this.scrollHeight = this.clientHeight = 100;
    this.scrollWidth = this.clientWidth = 100;
    for (const child of this.children) child.parentElement = this;
  }
  get id() {
    return this.attrs.id ?? "";
  }
  get type() {
    return this.attrs.type ?? (this.localName === "button" ? "submit" : "text");
  }
  get href() {
    return new URL(this.attrs.href, "https://site.test/").href;
  }
  get form() {
    return this.closest("form");
  }
  get textContent() {
    return [this.ownText, ...this.children.map((c) => c.textContent)].join(" ");
  }
  get isContentEditable() {
    return "contenteditable" in this.attrs;
  }
  get previousElementSibling() {
    const all = this.parentElement?.children ?? this.tree?.children ?? [];
    return all[all.indexOf(this) - 1] ?? null;
  }
  getAttribute(name) {
    return this.attrs[name] ?? null;
  }
  hasAttribute(name) {
    return name in this.attrs;
  }
  getRootNode() {
    let e = this;
    while (e.parentElement) e = e.parentElement;
    return e.tree ?? e.page;
  }
  *all() {
    for (const child of this.children) {
      yield child;
      yield* child.all();
    }
  }
  matches(list) {
    return list.split(",").some((one) => {
      const parts = one
        .trim()
        .match(/^[\w-]+|\[[^\]]+\]|:not\([^)]*\)+|:disabled|\*/g);
      return (parts ?? []).every((part) => {
        if (part === "*") return true;
        if (part === ":disabled") return "disabled" in this.attrs;
        if (part.startsWith(":not(")) return !this.matches(part.slice(5, -1));
        if (!part.startsWith("[")) return this.localName === part;
        const [name, value] = part.slice(1, -1).split("=");
        return value === undefined
          ? name in this.attrs
          : this.attrs[name] === value.replace(/['"]/g, "");
      });
    });
  }
  closest(selector) {
    for (let e = this; e; e = e.parentElement) if (e.matches(selector)) return e;
    return null;
  }
  querySelectorAll(selector) {
    return [...this.all()].filter((e) => e.matches(selector));
  }
  querySelector(selector) {
    return this.querySelectorAll(selector)[0] ?? null;
  }
  getBoundingClientRect() {
    const [left, top, width, height] = this.box ?? [0, 0, 1000, 1000];
    return { left, top, width, height };
  }
  attachShadow(...children) {
    const tree = {
      host: this,
      children,
      querySelectorAll: (s) =>
        children.flatMap((c) => [c, ...c.all()]).filter((e) => e.matches(s)),
      getElementById: (id) =>
        tree.querySelectorAll("*").find((e) => e.id === id) ?? null,
      elementFromPoint: (x, y) => under(tree.querySelectorAll("*"), x, y),
    };
    for (const child of children) child.tree = tree;
    this.shadowRoot = tree;
    return this;
  }
  focus() {
    this.getRootNode().activeElement = this;
  }
}
const under = (all, x, y) =>
  all.findLast((e) => {
    const r = e.getBoundingClientRect();
    return (
      e.box && x >= r.left && x < r.left + r.width && y >= r.top && y < r.top + r.height
    );
  }) ?? null;
const h = (tag, attrs, ...children) => new Element(tag, attrs, children);
const at = (box, element) => Object.assign(element, { box });

function page(children, { url = "https://site.test/", parent, size = 1000 } = {}) {
  const body = at([0, 0, size, size], h("body", {}, ...children));
  const html = at([0, 0, size, size], h("html", {}, body));
  const view = {
    innerWidth: size,
    innerHeight: size,
    origin: new URL(url).origin,
    location: new URL(url),
    length: 0,
    getComputedStyle: (e) => ({ cursor: "auto", visibility: "visible", ...e.style }),
  };
  view.parent = parent ?? view;
  const doc = {
    URL: url,
    defaultView: view,
    documentElement: html,
    scrollingElement: html,
    body,
    activeElement: body,
    querySelectorAll: (s) => html.querySelectorAll(s),
    elementFromPoint: (x, y) => under([html, ...html.all()], x, y),
  };
  html.page = doc;
  const ask = (purpose, x, y, expected = null, frame = undefined) => {
    const raw = evaluate(doc, {
      id: 4,
      at: { x: Math.round((65535 * x) / size), y: Math.round((65535 * y) / size) },
      purpose,
      expected,
      frame,
    });
    return JSON.parse(raw);
  };
  const hit = (...args) => ask(...args)?.result;
  return { doc, view, ask, hit };
}
const press = (a, b, x, y) => b.hit("Press", 1, 1, a.hit("Press", x, y).Ok.target);
const near = (value, pixels) => Math.abs((value * 1000) / 65535 - pixels) < 1;

test("a moved button is found by what it says, without any of it in the reply", () => {
  const a = page([at([100, 100, 200, 50], h("button", { id: "cart" }, "Open basket"))]);
  const b = page([
    at([0, 0, 90, 90], h("button", { id: "menu" }, "Menu")),
    at([500, 700, 200, 50], h("button", { id: "cart" }, "Open basket")),
  ]);
  const source = a.hit("Press", 150, 110).Ok;
  const found = b.hit("Press", 1, 1, source.target).Ok;
  assert.ok(near(found.at.x, 550) && near(found.at.y, 710));
  assert.doesNotMatch(JSON.stringify([source, found]), /site|cart|basket|button/i);
});

test("the same id on a button that says something else is another button", () => {
  const a = page([at([0, 0, 90, 90], h("button", { id: "ok" }, "Allow"))]);
  const b = page([at([0, 0, 90, 90], h("button", { id: "ok" }, "Reject"))]);
  assert.equal(press(a, b, 5, 5).Err, "Control");
  // Two of them, and the other one says it.
  const c = page([
    at([0, 0, 90, 90], h("button", { id: "ok" }, "Reject")),
    at([300, 0, 90, 90], h("button", { id: "yes" }, "Allow")),
  ]);
  assert.ok(near(press(a, c, 5, 5).Ok.at.x, 305));
});

test("counters and case make no difference to a name", () => {
  const a = page([at([0, 0, 90, 90], h("button", {}, "Comments (12)"))]);
  const b = page([
    at([0, 0, 90, 90], h("a", { href: "/x" }, "Comments (9)")),
    at([200, 0, 90, 90], h("button", {}, "COMMENTS  (9)")),
  ]);
  assert.ok(near(press(a, b, 5, 5).Ok.at.x, 205));
});

test("equal buttons keep their order", () => {
  const list = (top) => [0, 1, 2].map((i) =>
    at([0, top + i * 100, 400, 90], h("li", {}, at([10, top + i * 100 + 5, 80, 40], h("button", {}, "Add")))));
  const a = page([h("ul", {}, ...list(0))]);
  const b = page([at([0, 0, 1000, 100], h("aside", {})), h("ol", {}, ...list(400))]);
  assert.ok(near(press(a, b, 20, 210).Ok.at.y, 610));
});

test("an unnamed spot falls back to the same place in the closest named element", () => {
  const board = (left, kind) =>
    at([left, 100, 400, 400], h("section", { id: "board" }, at([left + 100, 200, 100, 100], kind)));
  const a = page([board(0, h("canvas", {}))]);
  const b = page([h("p", {}), board(500, h("canvas", {}))]);
  assert.ok(near(press(a, b, 110, 210).Ok.at.x, 610));
  // Not if that place now holds something with a name.
  const c = page([h("p", {}), board(500, h("button", {}, "Delete"))]);
  assert.equal(press(a, c, 110, 210).Err, "Control");
});

test("a covered or disabled control gets no click", () => {
  const button = (attrs = {}) => at([0, 0, 90, 90], h("button", { id: "go", ...attrs }, "Go"));
  const a = page([button()]);
  const covered = page([button(), at([0, 0, 1000, 1000], h("div", { id: "veil" }))]);
  assert.equal(press(a, covered, 5, 5).Err, "Layout");
  assert.equal(press(a, page([button({ disabled: "" })]), 5, 5).Err, "Control");
});

test("private fields and the forms around them are marked", () => {
  const SECRET = 1, GUARD = 2;
  const flags = (...fields) => {
    const p = page([h("form", {}, ...fields.map((f, i) => at([0, i * 100, 90, 90], f)))]);
    return fields.map((_, i) => p.hit("Press", 5, i * 100 + 5).Ok.target.flags & 3);
  };
  const send = () => h("button", {}, "Go");
  assert.deepEqual(flags(h("input", { type: "password" }), send()), [SECRET, GUARD]);
  assert.deepEqual(flags(h("input", { autocomplete: "section-a cc-number" }), send()), [SECRET, GUARD]);
  assert.deepEqual(flags(h("input", { autocomplete: "one-time-code" }), send()), [SECRET, GUARD]);
  assert.deepEqual(flags(h("input", { name: "cvc2" }), send()), [SECRET, GUARD]);
  assert.deepEqual(flags(h("input", { type: "search", name: "q" }), send()), [0, 0]);
  assert.deepEqual(flags(h("input", { type: "email", name: "email" }), send()), [0, 0]);
});

test("what is in a field is never part of a reply or a comparison", () => {
  const field = h("input", { name: "q" });
  Object.defineProperty(field, "value", { get() { throw new Error("read"); } });
  const a = page([at([0, 0, 90, 90], field)]);
  assert.ok(a.hit("Press", 5, 5).Ok);
});

test("a switch reports where it stands", () => {
  for (const name of ["aria-pressed", "aria-expanded", "aria-checked", "aria-selected"]) {
    const make = (value) => page([at([0, 0, 90, 90], h("button", { [name]: value }, "More"))]);
    const on = make("true").hit("Press", 5, 5).Ok.target;
    const off = make("false").hit("Press", 5, 5, on).Ok.target;
    assert.notDeepEqual(on.state, off.state, name);
  }
});

test("a dialog in a shadow root matches and counts as a cookie choice", () => {
  const CONSENT = 4;
  const make = (left, host) =>
    page([at([0, 0, 1000, 1000], h("div", { id: host })).attachShadow(
      at([0, 0, 900, 900], h("div", { role: "dialog", "aria-label": "Cookie settings" },
        at([left, 0, 90, 90], h("button", { "data-testid": "accept" }, "Accept")))),
    )]);
  const a = make(0, "r-817"), b = make(600, "r-264");
  const source = a.hit("Press", 5, 5).Ok;
  assert.ok(source.target.flags & CONSENT);
  assert.ok(near(b.hit("Press", 1, 1, source.target).Ok.at.x, 605));
});

test("a page on another origin never matches", () => {
  const make = (url) => page([at([0, 0, 90, 90], h("button", {}, "Pay"))], { url });
  const a = make("https://site.test/a?token=1");
  assert.ok(press(a, make("https://site.test/b"), 5, 5).Ok);
  assert.equal(press(a, make("https://site.test.evil.example/"), 5, 5).Err, "Page");
  assert.equal(press(a, make("http://site.test/"), 5, 5).Err, "Page");
  assert.equal(make("about:blank").hit("Press", 5, 5).Err, "Page");
});

test("a frame is named from outside and only that frame answers from inside", () => {
  const frame = at([100, 200, 400, 300], h("iframe", { title: "Choices" }));
  const outer = page([frame]);
  const inner = page([at([0, 0, 90, 90], h("button", {}, "OK"))], {
    url: "https://other.test/", parent: outer.view, size: 300,
  });
  const other = page([], { url: "https://ads.test/", parent: outer.view, size: 300 });
  frame.contentWindow = inner.view;
  Object.assign(outer.view, { length: 2, 0: other.view, 1: inner.view });
  const found = outer.ask("Press", 300, 350);
  assert.equal(found.frame.index, 1);
  assert.ok(Math.abs(found.at.x - 32768) < 2 && Math.abs(found.at.y - 32768) < 2);
  assert.deepEqual(found.area.map((v) => Math.round((v * 1000) / 65535)), [100, 200, 400, 300]);
  assert.ok(inner.hit("Press", 5, 5, null, [found.frame]).Ok);
  assert.equal(other.ask("Press", 5, 5, null, [found.frame]), null);
  assert.equal(outer.ask("Press", 5, 5, null, [found.frame]), null);
  assert.equal(inner.ask("Press", 5, 5), null);
});

test("focus moves to the same field before a key", () => {
  const make = () => page([
    at([0, 0, 90, 90], h("input", { name: "q", placeholder: "Search" })),
    at([0, 100, 90, 90], h("input", { name: "city", placeholder: "City" })),
  ]);
  const a = make(), b = make();
  const [, city] = a.doc.body.children;
  city.focus();
  const source = a.hit("Keyboard", 0, 0).Ok.target;
  assert.ok(b.hit("Keyboard", 0, 0, source).Ok);
  assert.equal(b.doc.activeElement, b.doc.body.children[1]);
  // A field that turned private in this page keeps the key out.
  const c = make();
  c.doc.body.children[1].attrs.type = "password";
  assert.ok(c.hit("Keyboard", 0, 0, source).Err);
});

test("only the matching option is chosen, and the page hears about it", () => {
  const make = (options) => {
    const select = at([0, 0, 90, 90], h("select", { name: "bird" }));
    select.options = options.map((o) => ({ textContent: o }));
    select.selectedIndex = 0;
    select.heard = [];
    select.dispatchEvent = (e) => select.heard.push(e.type);
    const p = page([select]);
    p.view.Event = class { constructor(type) { this.type = type; } };
    return { ...p, select };
  };
  const a = make(["Puffin", "Gannet"]);
  const b = make(["Gull", "Gannet", "Puffin"]);
  const c = make(["Gull"]);
  const before = a.hit("Press", 5, 5).Ok.target;
  a.select.selectedIndex = 1;
  const source = a.hit("Choice", 0, 0, before).Ok.target;
  assert.ok(b.hit("Choose", 0, 0, source).Ok);
  assert.equal(b.select.selectedIndex, 1);
  assert.deepEqual(b.select.heard, ["input", "change"]);
  assert.equal(c.hit("Choose", 0, 0, source).Err, "Control");
  assert.deepEqual(c.select.heard, []);
});

test("a list lines up by position when it has no named rows", () => {
  const make = (height) => {
    const list = at([0, 0, 500, 500], h("div", { id: "list" }));
    Object.assign(list, { scrollHeight: height, clientHeight: 500, style: { overflowY: "auto" } });
    list.scrollTo = (to) => (list.scrollTop = to.top);
    return { ...page([list]), list };
  };
  const a = make(1500), b = make(2500);
  a.list.scrollTop = 250;
  const wheel = a.hit("ScrollY", 5, 5).Ok.target;
  const source = a.hit("MeasureY", 5, 5, wheel).Ok.target;
  assert.ok(b.hit("AlignY", 0, 0, source).Ok);
  assert.ok(Math.abs(b.list.scrollTop - 500) < 1);
});

test("the built-in guide is the only page without a network address", () => {
  const p = page([at([0, 0, 90, 90], h("button", {}, "OK"))], { url: "https://site.test/" });
  p.doc.URL = "about:srcdoc";
  const ask = (port) =>
    JSON.parse(evaluate(p.doc, { id: 1, at: { x: 99, y: 99 }, purpose: "Press" }, port)).result;
  assert.ok(ask(8080).Ok);
  for (const port of [0, 80, 65536, "8080"]) assert.equal(ask(port).Err, "Page");
});
