// A page for the matcher, small enough to read.
const fs = require("node:fs");
const path = require("node:path");
const source = (name) =>
  fs.readFileSync(path.resolve(__dirname, "../../crates/compare/src", name), "utf8");
const evaluate = new Function(
  "document",
  "probe",
  "guide",
  "memory",
  `const mellowWords = ${source("words.json")};\n${source("target.js")}
  return JSON.stringify(mellowTarget(document, probe, guide, memory));`,
);

// Enough of a document to lay out boxes, hit-test them and match the fixed
// selectors. The engine tests cover the same routine in real browsers.
class Element {
  constructor(tag, attrs = {}, children = [], box) {
    this.localName = tag;
    this.attrs = attrs;
    this.children = children.filter((c) => typeof c !== "string");
    this.nodeType = 1;
    this.childNodes = children.map((c) => (typeof c === "string" ? { nodeType: 3, data: c } : c));
    this.box = box;
    this.style = {};
    this.checked = this.indeterminate = false;
    if (tag === "select") Object.assign(this, { options: [], selectedIndex: -1 });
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
    return this.childNodes.map((c) => c.data ?? c.textContent).join("");
  }
  get isContentEditable() {
    return "contenteditable" in this.attrs;
  }
  get previousElementSibling() {
    const all = this.parentElement?.children ?? this.tree?.children ?? [];
    return all[all.indexOf(this) - 1] ?? null;
  }
  get nextElementSibling() {
    const all = this.parentElement?.children ?? this.tree?.children ?? [];
    return all[all.indexOf(this) + 1] ?? null;
  }
  get childElementCount() {
    return this.children.length;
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
        .match(/^[\w-]+|[#.][\w-]+|\[[^\]]+\]|:not\([^)]*\)+|:disabled|\*/g);
      return (parts ?? []).every((part) => {
        if (part === "*") return true;
        if (part === ":disabled") return "disabled" in this.attrs;
        if (part.startsWith(":not(")) return !this.matches(part.slice(5, -1));
        if (part[0] === "#") return this.id === part.slice(1);
        if (part[0] === ".") return (this.attrs.class ?? "").split(/\s+/).includes(part.slice(1));
        if (!part.startsWith("[")) return this.localName === part;
        const [, name, op, value] = part.match(/^\[([\w-]+)(?:([*^]?=)(.*))?\]$/);
        const have = this.attrs[name], want = value?.replace(/['"]/g, "");
        if (!op) return name in this.attrs;
        return op === "=" ? have === want : !!have?.[op === "*=" ? "includes" : "startsWith"](want);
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
    const [left, top, width, height] = this.box ?? [0, 0, 600, 600];
    return { left, top, width, height };
  }
  attachShadow(...children) {
    const tree = {
      host: this,
      children,
      childNodes: children,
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
    getElementById: (id) => [...html.all()].find((e) => e.id === id) ?? null,
    elementFromPoint: (x, y) => under([html, ...html.all()], x, y),
  };
  html.page = doc;
  const memory = { frames: true };
  const ask = (purpose, x, y, expected = null) => {
    const raw = evaluate(doc, {
      id: 4,
      at: { x: Math.round((65535 * x) / size), y: Math.round((65535 * y) / size) },
      purpose,
      expected,
    }, undefined, memory);
    return JSON.parse(raw);
  };
  const hit = (...args) => ask(...args)?.result;
  return { doc, view, ask, hit, memory };
}

module.exports = { Element, at, evaluate, h, page };
