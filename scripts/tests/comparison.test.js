const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const evaluate = new Function(
  "document",
  "probe",
  "guide",
  "memory",
  "return JSON.stringify((" +
    fs.readFileSync(
      path.resolve(__dirname, "../../crates/compare/src/target.js"),
      "utf8",
    ) +
    ")(document,probe,guide,memory));",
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

test("a name counts with its digits, but not with its case", () => {
  const a = page([at([0, 0, 90, 90], h("button", {}, "Delete 3 items"))]);
  const make = (text) => page([at([200, 0, 90, 90], h("button", {}, text))]);
  assert.ok(near(press(a, make("DELETE  3 items"), 5, 5).Ok.at.x, 205));
  assert.equal(press(a, make("Delete 300 items"), 5, 5).Err, "Control");
});

const row = (top, text, control, tag = "li") =>
  h(tag, {}, at([0, top, 300, 40], h("span", {}, text)), at([500, top, 80, 40], control));
const remove = () => h("button", {}, "Delete");
const y = (result) => Math.round((result.Ok.at.y * 1000) / 65535);

test("a repeated button belongs to the text of its row, never to its place", () => {
  for (const tag of ["li", "tr", "div"]) {
    const list = (...names) =>
      page([h("main", {}, ...names.map((name, i) => row(i * 100, name, remove(), tag)))]);
    const a = list("Alpha", "Beta", "Gamma 1");
    const beta = a.hit("Press", 510, 110).Ok.target;
    const other = list("Gamma 1", "New", "Beta");
    assert.ok(Math.abs(y(other.hit("Press", 1, 1, beta)) - 210) <= 1);
    // The row is gone, or it is the only one left and another one.
    for (const names of [["Alpha", "Gamma 1"], ["Gamma 1"], ["Gamma 2", "Gamma 3"]])
      assert.equal(list(...names).hit("Press", 1, 1, beta).Err, "Control", tag);
    const gamma = a.hit("Press", 510, 210).Ok.target;
    assert.equal(list("Gamma 2").hit("Press", 1, 1, gamma).Err, "Control");
  }
});

test("rows that read the same are never told apart by their order", () => {
  const TWIN = 64;
  const list = (ids) =>
    page([h("ul", {}, ...ids.map((id, i) => row(i * 100, "Untitled", h("button", { id }, "Delete"))))]);
  const a = list(["", "", ""]);
  const source = a.hit("Press", 510, 110).Ok.target;
  assert.ok(source.flags & TWIN);
  assert.equal(list(["", "", ""]).hit("Press", 1, 1, source).Err, "Control");
  // Their ids can.
  const named = list(["d-1", "d-2"]).hit("Press", 510, 110).Ok.target;
  assert.equal(named.flags & TWIN, 0);
  assert.ok(Math.abs(y(list(["d-2", "d-1"]).hit("Press", 1, 1, named)) - 10) <= 1);
  assert.equal(list(["d-1", "d-3"]).hit("Press", 1, 1, named).Err, "Control");
});

test("a link only matches a link to the same address", () => {
  const link = (href) => h("a", { href }, "Open");
  const list = (...hrefs) =>
    page([h("ul", {}, ...hrefs.map((href, i) => h("li", {}, at([500, i * 100, 80, 40], link(href)))))]);
  const a = list("/orders/1", "/orders/2").hit("Press", 510, 10).Ok.target;
  assert.ok(Math.abs(y(list("/orders/2", "/orders/1?utm_source=x").hit("Press", 1, 1, a)) - 110) <= 1);
  assert.equal(list("/orders/2").hit("Press", 1, 1, a).Err, "Control");
  const item = list("/item?id=1").hit("Press", 510, 10).Ok.target;
  assert.equal(list("/item?id=2").hit("Press", 1, 1, item).Err, "Control");
});

test("a submit button belongs to the address of its form", () => {
  const make = (action, value) =>
    page([h("form", { action }, at([0, 0, 90, 90], h("button", { value }, "Delete")))]);
  const a = make("/orders/1/delete", "");
  assert.ok(press(a, make("/orders/1/delete", ""), 5, 5).Ok);
  assert.equal(press(a, make("/orders/2/delete", ""), 5, 5).Err, "Control");
  assert.equal(press(make("/delete", "1"), make("/delete", "2"), 5, 5).Err, "Control");
});

test("two controls that both fit are as good as none", () => {
  const close = (x) => at([x, 0, 90, 90], h("button", {}, "Close"));
  const a = page([close(0)]);
  assert.equal(press(a, page([close(0), close(300)]), 5, 5).Err, "Control");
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

const SECRET = 1, GUARD = 2, ACTS = 32;
const focused = (field, ...others) => {
  const p = page([...others, at([0, 0, 90, 90], field)]);
  field.focus();
  return p.hit("Keyboard", 5, 5).Ok.target.flags & SECRET;
};

test("private fields and the forms around them are marked", () => {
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

test("a private field is known by any of its names, in several languages", () => {
  for (const name of [
    "password", "pass", "pwd", "user_pass", "login-pass", "newPassword2", "passwd",
    "wachtwoord", "kennwort", "mot_de_passe", "contraseña", "senha", "card-number",
    "cvv", "cvc", "expiry", "otp", "totp", "pin", "iban", "verification_code", "2fa",
  ])
    assert.ok(focused(h("input", { type: "text", name })), name);
  for (const text of [
    "Card number", "Kaartnummer", "Numéro de carte", "Número de la tarjeta", "Passwort",
    "Mot de passe", "Contraseña", "Security code", "Beveiligingscode", "Einmalcode",
    "MM / YY", "Vervaldatum", "パスワード", "密码", "Hasło",
  ]) {
    const field = h("input", { name: "field1" });
    field.labels = [h("label", {}, text)];
    assert.ok(focused(field), text);
    const named = h("input", { "aria-labelledby": "hint name" });
    assert.ok(focused(named, h("p", { id: "name" }, text)), text);
  }
  for (const name of [
    "q", "search", "passenger", "compass", "passport_country", "email", "city",
    "zip", "postcode", "discount_code", "message", "spinner", "company", "description",
  ])
    assert.equal(focused(h("input", { type: "text", name })), 0, name);
});

test("a password that is shown for a moment stays private", () => {
  const field = h("input", { type: "password", name: "field1" });
  const p = page([h("form", {}, at([0, 0, 90, 90], field), at([0, 100, 90, 90], h("button", {}, "Go")))]);
  p.hit("Press", 5, 105);
  field.attrs.type = "text";
  field.focus();
  assert.ok(p.hit("Keyboard", 5, 5).Ok.target.flags & SECRET);
  assert.ok(p.hit("Press", 5, 105).Ok.target.flags & GUARD);
});

test("one box per digit and a component that hides its field are private", () => {
  const digit = h("input", { name: "d1" });
  digit.maxLength = 1;
  assert.ok(focused(digit));
  const host = at([0, 0, 90, 90], h("my-field", {}));
  const p = page([host]);
  p.doc.activeElement = host;
  assert.ok(p.hit("Keyboard", 5, 5).Ok.target.flags & SECRET);
  assert.equal(p.hit("Press", 5, 5).Err, "Control");
});

test("a sign-in is guarded whatever its button is made of", () => {
  const password = (attrs) => at([0, 0, 90, 90], h("input", { type: "password", ...attrs }));
  const spot = (el) => at([0, 100, 90, 90], el);
  const guard = (...children) => page(children).hit("Press", 5, 105).Ok.target.flags & GUARD;
  const form = (...children) => h("form", {}, ...children);
  assert.ok(guard(form(password(), spot(h("button", { type: "button" }, "Sign in")))));
  assert.ok(guard(form(password(), spot(h("a", { href: "#" }, "Sign in")))));
  assert.ok(guard(form(password(), spot(h("div", { onclick: "x" }, "Sign in")))));
  assert.ok(guard(form(password(), h("button", {}, spot(h("span", { role: "button" }, "Pay"))))));
  // Without a form, the fields next to the button count.
  const search = h("header", {}, h("input", { type: "search" }), spot(h("button", {}, "Search")));
  assert.ok(guard(h("div", {}, password(), spot(h("button", {}, "Sign in")))));
  assert.equal(guard(h("div", {}, password()), search), 0);
  // A label can stand in for the button, and a field can sit outside the form.
  const button = h("button", { id: "s" }, "Sign in");
  const label = spot(h("label", { for: "s" }, "Sign in"));
  label.control = button;
  assert.ok(guard(form(password(), button, label)));
  const outside = form(spot(h("button", {}, "Sign in")));
  const field = password({ form: "f" });
  Object.defineProperty(field, "form", { value: outside });
  assert.ok(guard(outside, field));
  // The cookie dialog on a sign-in page is not a sign-in.
  const cookies = h("div", { id: "cookie-banner" }, spot(h("button", {}, "Accept")));
  assert.equal(guard(h("main", {}, password()), cookies), 0);
  assert.equal(guard(form(password(), spot(h("a", { href: "/forgot" }, "Forgot?")))), 0);
});

test("a focused button says that a key can press it", () => {
  const button = at([0, 100, 90, 90], h("button", {}, "Sign in"));
  const p = page([h("form", {}, at([0, 0, 90, 90], h("input", { type: "password" })), button)]);
  button.focus();
  const { flags } = p.hit("Keyboard", 5, 5).Ok.target;
  assert.equal(flags & (GUARD | ACTS), GUARD | ACTS);
});

test("a page can't hide a field by naming another one after a method", () => {
  // Named elements shadow the properties of a form and of the document.
  class Node {}
  const field = at([0, 0, 90, 90], h("input", { type: "password" }));
  const button = at([0, 100, 90, 90], h("button", {}, "Go"));
  const form = h("form", {}, field, button);
  const p = page([form]);
  const method = (name) => ({ value: Element.prototype[name], configurable: true });
  p.view.Element = class {};
  for (const name of ["getAttribute", "querySelectorAll", "getRootNode"]) {
    Object.defineProperty(p.view.Element.prototype, name, method(name));
    Object.defineProperty(form, name, { value: field });
  }
  const all = p.doc.querySelectorAll, active = p.doc.activeElement;
  p.view.Document = class extends Node {};
  Object.defineProperty(p.view.Document.prototype, "querySelectorAll", { value: (s) => all(s) });
  Object.defineProperty(p.view.Document.prototype, "activeElement", { get: () => active });
  p.doc.querySelectorAll = p.doc.activeElement = field;
  assert.ok(p.hit("Press", 5, 105).Ok.target.flags & GUARD);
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

test("a frame sends the question on, for the caller to find its document", () => {
  const frame = at([100, 200, 400, 300], h("iframe", { title: "Choices", src: "https://cmp.test/a?session=1" }));
  const outer = page([frame]);
  const found = outer.ask("Press", 300, 350);
  assert.deepEqual(found.frame, { id: 0 });
  assert.equal(outer.memory.frame, frame);
  assert.ok(Math.abs(found.at.x - 32768) < 2 && Math.abs(found.at.y - 32768) < 2);
  assert.deepEqual(found.area.map((v) => Math.round((v * 1000) / 65535)), [100, 200, 400, 300]);
  // The other page finds its own copy, but not a frame from elsewhere.
  const peer = (src, ...more) => page([at([500, 0, 90, 90], h("iframe", { title: "Choices", src })), ...more]);
  assert.ok(peer("https://cmp.test/a?session=2").ask("Frame", 1, 1, found.target).frame);
  assert.equal(peer("https://ads.test/a").hit("Frame", 1, 1, found.target).Err, "Control");
  const twice = peer("https://cmp.test/a", at([0, 500, 90, 90], h("iframe", { title: "Choices", src: "https://cmp.test/a" })));
  assert.equal(twice.hit("Frame", 1, 1, found.target).Err, "Control");
});

test("embedded pages are frames too, whatever the element", () => {
  for (const tag of ["iframe", "embed", "object"]) {
    const frame = at([0, 0, 400, 300], h(tag, { src: "https://pay.test/" }));
    frame.contentWindow = {};
    const p = page([frame]);
    assert.ok(p.ask("Press", 5, 5).frame, tag);
    p.doc.activeElement = frame;
    assert.ok(p.ask("Keyboard", 5, 5).frame, tag);
  }
});

test("a frame under something else doesn't get the click that goes there", () => {
  const frame = () => at([100, 200, 400, 300], h("iframe", { title: "Choices" }));
  const open = page([frame()]);
  assert.ok(open.ask("Cover", 300, 350).frame);
  assert.equal(open.hit("Cover", 50, 50).Err, "Layout");
  const covered = page([frame(), at([0, 0, 1000, 1000], h("button", {}, "Buy now"))]);
  assert.equal(covered.hit("Cover", 300, 350).Err, "Layout");
});

test("every document has a mark of its own and counts what it was given", () => {
  const field = at([0, 0, 90, 90], h("input", { name: "q" }));
  const heard = {};
  const p = page([field]), other = page([field]);
  p.view.addEventListener = (type, fn) => (heard[type] = fn);
  const first = p.hit("Press", 5, 5).Ok;
  heard.keydown({ isTrusted: true });
  heard.keydown({ isTrusted: false });
  heard.input({ isTrusted: true });
  const second = p.hit("Press", 5, 5).Ok;
  assert.deepEqual(first.page, second.page);
  assert.equal(second.beat - first.beat, 2);
  assert.notDeepEqual(other.hit("Press", 5, 5).Ok.page, first.page);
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

// Only an empty, plain field takes the sample. Everything else is left alone.
function samplePage(attrs = {}) {
  const field = at([0, 0, 90, 90], h("input", { name: "note", ...attrs }));
  Object.assign(field, { value: "", isConnected: true, maxLength: -1, events: [] });
  field.setRangeText = (text) => (field.value = text);
  field.dispatchEvent = (e) => (field.events.push(e.type), true);
  Object.defineProperty(field, "type", { value: attrs.type ?? "text", writable: true });
  const box = h("div", {}, field);
  const p = page([box]);
  p.view.InputEvent = class {
    constructor(type, init) {
      Object.assign(this, init, { type });
    }
  };
  p.doc.activeElement = p.doc.body;
  return { ...p, field, box };
}

test("sample text leaves sensitive, populated, masked and submitted fields alone", () => {
  for (const change of [
    (f) => (f.type = "password"),
    (f) => (f.type = "email"),
    (f) => (f.type = "file"),
    (f) => (f.type = "number"),
    (f) => (f.value = "private"),
    (f) => (f.readOnly = true),
    (f) => (f.disabled = true),
    (f) => (f.isConnected = false),
    (f) => (f.maxLength = 6),
    (f) => (f.attrs.form = "profile"),
    (f) => (f.attrs.autocomplete = "current-password"),
    (f) => (f.attrs.autocomplete = "one-time-code"),
    (f) => (f.attrs.autocomplete = "cc-number"),
    (f) => (f.attrs.inputmode = "numeric"),
    (f) => (f.attrs.name = "password"),
    (f) => (f.attrs.name = "otp"),
    (f) => (f.attrs.name = "PIN"),
    (f) => (f.attrs["aria-label"] = "One time code"),
    (f) => (f.attrs["aria-disabled"] = "true"),
    (f) => (f.labels = [h("label", {}, "Card number")]),
    (f, { box }) => (box.localName = "form"),
    (f, { box }) => (box.localName = "dialog"),
    (f, { box }) => (box.attrs["aria-hidden"] = "true"),
    (f) => (f.style = { opacity: "0" }),
    (f) => (f.style = { webkitTextSecurity: "disc" }),
  ]) {
    const p = samplePage();
    const check = p.hit("SampleField", 5, 5).Ok;
    change(p.field, p);
    assert.equal(p.hit("SampleField", 5, 5).Err, "Sensitive", String(change));
    const reply = p.ask("InsertSample", 5, 5, check.target);
    assert.ok(reply.result.Err, String(change));
    assert.doesNotMatch(JSON.stringify(reply), /private/);
    assert.deepEqual(p.field.events, []);
  }
});

test("nothing is inserted after a cancelled event or last-moment change", () => {
  for (const mutate of [
    () => false,
    ({ field }) => (field.value = "user input"),
    ({ field }) => (field.readOnly = true),
    ({ field }) => (field.type = "password"),
    ({ field }) => (field.attrs["aria-label"] = "Something else"),
    ({ doc }) => (doc.URL = "https://site.test/other"),
    ({ doc }) => (doc.activeElement = h("input", {})),
    ({ doc }) => (doc.elementFromPoint = () => h("div", {})),
  ]) {
    const p = samplePage();
    const checked = p.hit("SampleField", 5, 5).Ok;
    let fired = 0;
    p.field.dispatchEvent = (e) => {
      assert.equal(e.type, "beforeinput");
      ++fired;
      return mutate(p);
    };
    assert.ok(p.hit("InsertSample", 5, 5, checked.target).Err, String(mutate));
    assert.equal(fired, 1);
    assert.notEqual(p.field.value, "Café 42");
  }
});

test("the sample goes into the matching empty field once", () => {
  const a = samplePage(), b = samplePage();
  const source = a.hit("SampleField", 5, 5).Ok.target;
  const there = b.hit("SampleField", 0, 0, source).Ok;
  b.field.dispatchEvent = (e) => (b.field.events.push([e.type, e.data]), true);
  const x = (there.at.x * 1000) / 65535, y = (there.at.y * 1000) / 65535;
  assert.ok(b.hit("InsertSample", x, y, there.target).Ok);
  assert.equal(b.field.value, "Café 42");
  assert.deepEqual(b.field.events, [["beforeinput", "Café 42"], ["input", "Café 42"]]);
});

test("the name of a site never makes its buttons cookie choices", () => {
  const CONSENT = 4;
  for (const host of ["insomniacookies.test", "privacytools.test", "consent.test"]) {
    const flags = (parent) =>
      page([at([0, 0, 90, 30], h("button", {}, "Reorder"))], { url: `https://${host}/orders/10`, parent })
        .hit("Press", 5, 5).Ok.target.flags & CONSENT;
    assert.equal(flags(), 0, host);
    assert.ok(flags({}), host);
  }
});
