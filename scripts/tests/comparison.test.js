const test = require("node:test");
const assert = require("node:assert/strict");
const { Element, at, evaluate, h, page } = require("./comparison-page.js");
const press = (a, b, x, y) => b.hit("Press", 1, 1, a.hit("Press", x, y).Ok.target);
// Something to read around a control, as on any real page.
const box = (...children) => h("section", {}, "Everything for your next trip", ...children);
const near = (value, pixels) => Math.abs((value * 1000) / 65535 - pixels) < 1;

test("a moved button is found by what it says, without any of it in the reply", () => {
  const a = page([box(at([100, 100, 200, 50], h("button", { id: "cart" }, "Open basket")))]);
  const b = page([
    at([0, 0, 90, 90], h("button", { id: "menu" }, "Menu")),
    box(at([500, 700, 200, 50], h("button", { id: "cart" }, "Open basket"))),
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
  const both = (left, id) => box(
    at([left ? 300 : 0, 0, 90, 90], h("button", { id }, "Allow")),
    at([left ? 0 : 300, 0, 90, 90], h("button", { id: "ok" }, "Reject")),
  );
  const c = page([both(300, "yes")]);
  assert.ok(near(press(page([both(0, "ok")]), c, 5, 5).Ok.at.x, 305));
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
  // Frameworks number their ids by position. Those say nothing either.
  const named = list(["d-1", "d-2"]).hit("Press", 510, 110).Ok.target;
  assert.ok(named.flags & TWIN);
  for (const ids of [["d-1", "d-2"], ["d-2", "d-1"], ["d-1", "d-3"]])
    assert.equal(list(ids).hit("Press", 1, 1, named).Err, "Control");
});

test("a link only matches a link to the same address", () => {
  const link = (href) => h("a", { href }, "Open");
  const list = (...hrefs) =>
    page([h("ul", {}, ...hrefs.map((href, i) => h("li", {}, "Order of May", at([500, i * 100, 80, 40], link(href)))))]);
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
    "q", "search", "passenger", "compass", "email", "city",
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
  const cookies = h("div", { id: "onetrust-banner-sdk" }, spot(h("button", { id: "onetrust-accept-btn-handler" }, "Accept")));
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

// The three rules, each tried on a family of pages instead of on one case.
const TWIN = 64, ORDINARY = 256, UNKNOWN = 512;

test("a control only matches where everything around it reads the same", () => {
  const img = (attrs) => h("img", attrs);
  const field = (value, attrs = {}) =>
    Object.assign(h("input", { "aria-label": "Title", value, ...attrs }), { value });
  const choice = (checked) =>
    Object.assign(h("input", { type: "checkbox", "aria-label": "Gift" }), { checked });
  const list = (...options) =>
    Object.assign(h("select", { "aria-label": "Size" }), {
      options: options.map((textContent) => ({ textContent })), selectedIndex: 0,
    });
  // What tells one item from another, and the same item on another visit.
  const family = {
    text: [["Beta"], ["  BETA\n "], ["Gamma"]],
    digits: [["Order 12"], ["Order 12"], ["Order 120"]],
    "long text": [["Beta " + "x ".repeat(900)], ["Beta " + "x ".repeat(900)], ["Gamma " + "x ".repeat(900)]],
    "text in an element": [[h("b", {}, "Beta")], [h("b", {}, "Beta")], [h("b", {}, "Gamma")]],
    "picture name": [[img({ alt: "Beta", src: "/a.png" })], [img({ alt: "Beta", src: "/a.png?w=90" })], [img({ alt: "Gamma", src: "/a.png" })]],
    "picture address": [[img({ src: "/beta.png" })], [img({ "data-src": "/beta.png", src: "data:," })], [img({ src: "/gamma.png" })]],
    "picture by number": [[img({ src: "/p?id=1&w=90" })], [img({ src: "/p?w=200&id=1" })], [img({ src: "/p?id=2&w=90" })]],
    background: [
      [h("i", { style: "background-image:url(/b.png)" })],
      [h("i", { style: "color:red;background:url('/b.png')" })],
      [h("i", { style: "background-image:url(/g.png)" })],
    ],
    "input value": [[field("Beta")], [field("Beta")], [field("Gamma")]],
    "nameless input": [[field("Beta", { "aria-label": "" })], [field("Beta", { "aria-label": "" })], [field("Gamma", { "aria-label": "" })]],
    "hidden number": [["Item", h("input", { type: "hidden", value: "51" })], ["Item", h("input", { type: "hidden", value: "51" }), h("input", { type: "hidden", value: "r4nd0m-t0k3n" })], ["Item", h("input", { type: "hidden", value: "52" })]],
    "checked box": [["Item", choice(true)], ["Item", choice(true)], ["Item", choice(false)]],
    "chosen option": [["Item", list("Small")], ["Item", list("Small", "Large")], ["Item", list("Large")]],
    "link address": [["Item", h("a", { href: "/o/1?s=abc" }, "View")], ["Item", h("a", { href: "/o/1?s=xyz&utm_source=a" }, "View")], ["Item", h("a", { href: "/o/2?s=abc" }, "View")]],
    "link with a number": [["Item", h("a", { href: "/o?id=1" }, "View")], ["Item", h("a", { href: "/o?id=1" }, "View")], ["Item", h("a", { href: "/o?id=2" }, "View")]],
    "name of a group": [[h("div", { "aria-label": "Beta" })], [h("div", { "aria-label": "Beta" })], [h("div", { "aria-label": "Gamma" })]],
    "shadow tree": [[h("my-name", {}).attachShadow(h("b", {}, "Beta"))], [h("my-name", {}).attachShadow(h("b", {}, "Beta"))], [h("my-name", {}).attachShadow(h("b", {}, "Gamma"))]],
  };
  const controls = {
    button: (i) => h("button", { id: "menu-button-" + i }, "Delete"),
    link: (i) => h("a", { href: "#", id: "a" + i }, "Delete"),
    role: (i) => h("span", { role: "button", "data-testid": "row-" + i }, "Delete"),
    "plain text": () => h("div", {}, "Delete"),
    icon: () => h("button", {}, h("svg", {}, h("path", { d: "M1 2h3" }))),
  };
  const place = {
    "a card": (...c) => h("div", {}, ...c),
    "a list item": (...c) => h("ul", {}, h("li", {}, ...c)),
    "a table row": (...c) => h("table", {}, h("tr", {}, h("td", {}, c[0]), h("td", {}, ...c.slice(1)))),
    "a form": (...c) => h("form", {}, ...c),
    "the page": null,
  };
  const spot = (top, el) => at([0, top, 90, 30], el);
  let cases = 0;
  for (const [kind, make] of Object.entries(controls))
    for (const [where, wrap] of Object.entries(place))
      for (const what of Object.keys(family)) {
        const name = `${what}, ${kind} in ${where}`;
        // Each page gets elements of its own.
        const copy = (e) => (typeof e === "string" ? e : clone(e));
        const item = (n, i) => {
          const inner = [...family[what][n].map(copy), spot(i * 100, make(i))];
          return wrap ? [wrap(...inner)] : inner;
        };
        const lead = page([h("main", {}, ...item(0, 0))]);
        const source = lead.hit("Press", 5, 5).Ok?.target;
        assert.ok(source, name);
        const same = page([h("main", {}, ...item(1, 3))]).hit("Press", 1, 1, source);
        assert.ok(same.Ok, `${name}: ${JSON.stringify(same)}`);
        assert.equal(page([h("main", {}, ...item(2, 0))]).hit("Press", 1, 1, source).Err, "Control", name);
        cases++;
        // In a list with the other one, only the right one gets it.
        if (!wrap || where === "a form") continue;
        const pair = page([h("main", {}, ...item(2, 0), ...item(0, 1))]);
        const beta = pair.hit("Press", 5, 105).Ok.target;
        assert.equal(beta.flags & TWIN, 0, name);
        assert.equal(page([h("main", {}, ...item(2, 0))]).hit("Press", 1, 1, beta).Err, "Control", name);
        const turned = page([h("main", {}, ...item(1, 0), ...item(2, 1))]).hit("Press", 1, 1, beta);
        assert.ok(turned.Ok && y(turned) < 90, name);
        cases += 2;
      }
  assert.ok(cases > 800, String(cases));
});
// A copy with everything that a test set on the original.
function clone(e) {
  const to = new Element(
    e.localName,
    { ...e.attrs },
    e.childNodes.map((c) => (c.nodeType === 3 ? c.data : clone(c))),
    e.box,
  );
  for (const key of ["value", "checked", "options", "selectedIndex", "style"])
    if (Object.hasOwn(e, key)) to[key] = e[key];
  if (e.shadowRoot) to.attachShadow(...e.shadowRoot.children.map(clone));
  return to;
}

test("the heading above a control and the page in its frame count as well", () => {
  const steps = {
    heading: (n) => [h("h2", {}, "Step " + n)],
    "heading further out": (n) => [h("header", {}, h("div", {}, h("h1", {}, "Step " + n))), h("p", {}, "Fill this in, please. It is short.")],
    "role heading": (n) => [h("div", { role: "heading" }, "Step " + n)],
    legend: (n) => [h("legend", {}, "Step " + n)],
  };
  const next = (children, at_ = 0) => [
    ...children,
    h("div", {}, "All fields are required, so fill in every one.", at([0, at_, 90, 30], h("button", {}, "Next"))),
  ];
  for (const [name, make] of Object.entries(steps)) {
    const source = page([h("main", {}, ...next(make(2)))]).hit("Press", 5, 5).Ok.target;
    assert.ok(page([h("main", {}, ...next(make(2), 300))]).hit("Press", 1, 1, source).Ok, name);
    assert.equal(page([h("main", {}, ...next(make(1)))]).hit("Press", 1, 1, source).Err, "Control", name);
    // A heading that comes after the button belongs to something else.
    const more = h("h2", {}, "Questions about step 1");
    assert.ok(page([h("main", {}, ...next(make(2)), more)]).hit("Press", 1, 1, source).Ok, name);
  }
  // A bar that sticks to the window says nothing by itself. The page does.
  const sticky = (n) => page([
    h("main", {}, h("h2", {}, "Step " + n)),
    Object.assign(h("div", {}, at([0, 0, 90, 30], h("button", {}, "Next"))), { style: { position: "fixed" } }),
  ]);
  const source = sticky(2).hit("Press", 5, 5).Ok.target;
  assert.ok(sticky(2).hit("Press", 1, 1, source).Ok);
  assert.equal(sticky(1).hit("Press", 1, 1, source).Err, "Control");
  // A dialog has a name of its own. The page behind it doesn't matter.
  const dialog = (name, behind) => page([
    h("h1", {}, behind),
    h("div", { role: "dialog", "aria-label": name }, "Are you sure about this one?", at([0, 0, 90, 30], h("button", {}, "Yes"))),
  ]);
  const yes = dialog("Archive", "Inbox").hit("Press", 5, 5).Ok.target;
  assert.ok(dialog("Archive", "Inbox (2)").hit("Press", 1, 1, yes).Ok);
  assert.equal(dialog("Delete", "Inbox").hit("Press", 1, 1, yes).Err, "Control");

  // Inside a frame the app sees no address, so the page compares it.
  const framed = (url, id) => page(
    [h("div", { id }, "Everything for your next trip", at([0, 0, 90, 30], h("button", { class: "cmpboxbtn" }, "Reject all")))],
    { url, parent: {} },
  );
  const first = framed("https://a.test/orders/1").hit("Press", 5, 5).Ok.target;
  for (const url of ["/orders/2", "/orders/1?step=2", "/"])
    assert.equal(framed("https://a.test" + url).hit("Press", 1, 1, first).Err, "Control", url);
  assert.ok(framed("https://a.test/orders/1?utm_source=x").hit("Press", 1, 1, first).Ok);
  // The address of a consent page holds the visit.
  const cookies = framed("https://a.test/cmp?visit=1", "cmpbox").hit("Press", 5, 5).Ok.target;
  assert.ok(framed("https://a.test/cmp?visit=2", "cmpbox").hit("Press", 1, 1, cookies).Ok);
  assert.equal(framed("https://a.test/cmp?visit=2", "orders").hit("Press", 1, 1, { ...cookies, flags: 0 }).Err, "Control");
});

test("the rest of the page may differ once something beside a control says what it is", () => {
  const make = (beside, elsewhere) => page([h("main", {},
    h("div", {}, h("span", {}, beside), at([0, 0, 90, 30], h("button", {}, "Dim"))),
    h("p", {}, elsewhere))]);
  const source = make("Lamp", "3 visitors").hit("Press", 5, 5).Ok.target;
  assert.ok(make("Lamp", "9 visitors").hit("Press", 1, 1, source).Ok);
  assert.equal(make("Fan", "3 visitors").hit("Press", 1, 1, source).Err, "Control");
  // With nothing beside it, the page is all there is to go by.
  const bare = make("", "3 visitors").hit("Press", 5, 5).Ok.target;
  assert.ok(make("", "3 visitors").hit("Press", 1, 1, bare).Ok);
  assert.equal(make("", "9 visitors").hit("Press", 1, 1, bare).Err, "Control");
});

test("a picture that still has to load doesn't keep a pane out", () => {
  const banner = (img, text = "We and our partners use cookies for this.") =>
    page([h("div", {}, img && h("img", img), text, at([0, 0, 90, 30], h("button", {}, "Accept")))].filter(Boolean));
  const loaded = banner({ src: "/logo.png" }).hit("Press", 5, 5).Ok.target;
  for (const attrs of [{ src: "data:image/gif;base64,R0lGOD" }, {}, { src: "blob:https://site.test/1" }])
    assert.ok(banner(attrs).hit("Press", 1, 1, loaded).Ok, JSON.stringify(attrs));
  // With too little text, the picture is all there is to go by.
  const bare = banner({ src: "/beta.png" }, "Item").hit("Press", 5, 5).Ok.target;
  assert.equal(banner({}, "Item").hit("Press", 1, 1, bare).Err, "Control");
});

const CONSENT = 4;
const consents = (button, around = (b) => b, options) => {
  const spot = at([0, 0, 90, 30], typeof button === "string" ? h("button", {}, button) : button);
  return page([around(spot)], options).hit("Press", 5, 5).Ok.target.flags & (CONSENT | GUARD);
};

const words = JSON.parse(require("node:fs").readFileSync(require("node:path").resolve(__dirname, "../../crates/compare/src/words.json"), "utf8"));
const listed = (name) => words[name].join("|").split("|");

test("only a host of a consent platform makes a page about cookies", () => {
  for (const host of ["insomniacookies.test", "privacytools.test", "consent.test", "cookiebot.com", "www.usercentrics.eu"])
    for (const parent of [undefined, {}])
      assert.equal(consents("Accept", undefined, { url: `https://${host}/orders/10?visit=1`, parent }), 0, host);
  // Each of them counts as a whole, and never as the start of another one.
  let cases = 0;
  for (const entry of listed("consent_hosts")) {
    const host = entry.replace("*", "cdn");
    assert.equal(consents("Accept", undefined, { url: `https://${host}/m?a=1` }), CONSENT, host);
    for (const other of [`${host}.evil.test`, `${host}-cdn.test`, `x${host}`, `evil.test/${host}`, `${host.split(".").slice(0, -1).join(".")}.test`]) {
      if (entry[0] === "*" && other === `x${host}`) continue;
      assert.equal(consents("Accept", undefined, { url: `https://${other}/m?a=1` }), 0, other);
      cases++;
    }
  }
  assert.ok(cases > 250);
});

test("a frame is a message of Sourcepoint by its parts as well as by its address", () => {
  const button = (attrs = { class: "message-component message-button" }) => h("button", attrs, "Accept all");
  const message = (b) => h("div", { class: "message-container" }, h("div", { class: "message type-modal" }, b));
  for (const query of ["?message_id=1&consentUUID=null", "?consent_origin=https://x.test"]) {
    const url = "https://consent.site.test/index.html" + query;
    assert.equal(consents(button(), message, { url, parent: {} }), CONSENT);
    assert.equal(consents(button(), message, { url }), 0);
    assert.equal(consents(button(), (b) => h("div", {}, b), { url, parent: {} }), 0);
    assert.equal(consents(button({}), message, { url, parent: {} }), 0);
    // A payment frame can carry any word in its address.
    assert.equal(consents("Accept", undefined, { url, parent: {} }), 0);
  }
  assert.equal(consents(button(), message, { url: "https://site.test/", parent: {} }), 0);
});

const choices = [
  "Accept all", "Agree & continue", "Reject all", "Necessary cookies only", "Confirm my choices", "Manage options",
  "Got it", "OK", "Akkoord", "Alles accepteren", "Weigeren", "Alleen noodzakelijke cookies", "Keuzes opslaan",
  "Alle akzeptieren", "Ablehnen", "Nur notwendige Cookies", "Auswahl speichern", "Tout accepter", "Continuer sans accepter",
  "Aceptar todo", "Rechazar", "Accetta tutti", "Rifiuta", "Aceitar tudo", "Acceptér alle", "Godkänn alla", "Akceptuję wszystkie",
  "Принять все", "同意する", "すべて拒否", "接受", "동의", "Yes, I agree", "I do not agree", "Reject Non-Essential", "Let me choose",
  "Accept all and close", "Doorgaan zonder te accepteren", "Stel voorkeuren in", "Customize settings, Opens the preference center dialog",
  "Akkoord: gegevensverwerking accepteren en sluiten", "Accept the use of cookies and other data for the purposes described",
  "Akkoord gaan met het gebruik van cookies en andere gegevens voor de beschreven doeleinden",
];
// One simple selector of the list as an element, with a child.
function made(selector, ...children) {
  const attrs = {};
  for (const [, name, value] of selector.matchAll(/\[([\w-]+)(?:\^?=([^\]]*))?\]/g)) attrs[name] = (value ?? "") + "1";
  const plain = selector.replace(/\[[^\]]*\]/g, "");
  const id = plain.match(/#([\w-]+)/)?.[1];
  const name = plain.match(/\.([\w-]+)/)?.[1];
  if (id) attrs.id = id;
  if (name) attrs.class = "x " + name;
  return h(plain.match(/^[\w-]+/)?.[0] ?? "div", attrs, ...children);
}
const platforms = words.consent_platforms.flatMap((line) => {
  const [boxes, buttons] = line.split(" => ").map((side) => side.split(","));
  return boxes.flatMap((box) => buttons.map((button) => [box, button]));
});

test("a cookie choice says so itself, in the window of a consent platform", () => {
  assert.ok(platforms.length > 60);
  for (const [box, button] of platforms)
    assert.equal(consents("Accept all", (b) => made(box, h("p", {}, "We use cookies"), made(button, b))), CONSENT, `${box} ${button}`);
  const onetrust = (b) => h("div", { id: "onetrust-banner-sdk" }, "We use cookies", h("div", { id: "onetrust-accept-btn-handler" }, b));
  for (const text of choices) assert.equal(consents(text, onetrust), CONSENT, text);
});

test("the name of a platform on anything else makes no cookie choice", () => {
  let cases = 0;
  for (const [box, button] of platforms) {
    const names = { "the window alone": (b) => made(box, b), "the button alone": (b) => h("div", {}, made(button, b)),
      "the button around the window": (b) => made(button, made(box, b)), "around the page": (b) => made(box, h("main", {}, "All of it"), made(button, b)) };
    // The same word as another kind of name.
    const word = box.match(/^[#.]([\w-]+)$/)?.[1];
    if (word && !platforms.some(([other, same]) => same === button && other === (box[0] === "#" ? "." : "#") + word))
      names["another kind"] = (b) => h("div", box[0] === "#" ? { class: word } : { id: word }, made(button, b));
    for (const [name, around] of Object.entries(names)) {
      assert.equal(consents("Accept", around), 0, `${box} ${button}: ${name}`);
      cases++;
    }
  }
  for (const name of ["ccc", "klaro", "cc-main", "cc-window", "cmpbox", "truste", "consent", "cookie"])
    for (const attrs of [{ id: name }, { class: name }, { class: `card ${name}` }])
      assert.equal(consents("Accept", (b) => h("div", attrs, "An invitation", b)), 0, name);
  assert.ok(cases > 250);
});

test("one other word makes it no cookie choice any more", () => {
  const around = (b) => h("div", { role: "dialog", "aria-label": "Cookie settings" }, b);
  const actions = [
    "create account", "register", "delete history", "send", "send application", "offer", "delete", "download", "install", "share",
    "invite", "join", "start trial", "submit", "unsubscribe", "upload", "publish", "post", "call", "transfer", "book", "pay", "log in",
    "sign up", "subscribe", "order", "account aanmaken", "verzenden", "verwijderen", "uitnodiging", "betalen", "Konto erstellen", "löschen",
    "senden", "créer un compte", "supprimer", "enviar", "crear cuenta", "invia", "elimina", "radera", "wyślij", "удалить", "送信", "删除", "삭제",
    "invitation", "location", "notifications", "microphone", "terms", "contract", "friend request", "challenge", "meeting",
  ];
  let cases = 0;
  for (const word of ["Accept", "Agree", "Allow", "Akkoord", "Akzeptieren", "Accepter", "Aceptar", "Accetta"])
    for (const action of actions)
      for (const text of [`${word} and ${action}`, `${action} & ${word}`, `${word} ${action}`, `${word} all cookies and ${action}`]) {
        assert.equal(consents(text, around) & CONSENT, 0, text);
        cases++;
      }
  for (const text of ["Delete", "Send", "Add to cart", "Close my account", "Save recipe", "Continue", "Close", "Cookies", "All", "More", "Yes"])
    assert.equal(consents(text, around), 0, text);
  assert.equal(consents(h("button", { "aria-label": "Accept" }, "Accept and pay"), around), GUARD);
  assert.ok(cases > 1700);
});

test("no other dialog is about the cookies of a site", () => {
  const dialog = (title) => [
    (b) => h("div", { role: "dialog", "aria-label": title }, b),
    (b) => h("dialog", {}, h("h2", {}, title), b),
  ];
  for (const title of listed("consent_titles"))
    for (const around of dialog(title[0].toUpperCase() + title.slice(1))) assert.equal(consents("Accept", around), CONSENT, title);
  for (const title of ["This website uses cookies", "Mogen we cookies gebruiken?", "Jouw cookie-instellingen", "Diese Website verwendet Cookies", "Nous utilisons des cookies"])
    for (const around of dialog(title)) assert.equal(consents("Accept", around), CONSENT, title);
  for (const title of [
    "Chocolate chip cookies", "Cookies & Cream", "Cookies", "Cookie", "Oatmeal cookie recipe", "Invitation from Cookies & Cream", "Cookie exchange party",
    "Fortune cookie", "Cookie dough", "Girl Scout cookies", "Koekjes en cookies", "Plätzchen und Cookies", "Cookie Monster", "Your cookies are ready", "Cookie jar settings",
    "Privacy consent", "Consent settings", "Consent preferences", "Parental consent", "Consent to treatment", "Patient consent form", "We value your privacy",
    "Privacy settings", "Terms of use", "Permissions", "Connect your account", "Accept invitation", "Toestemming", "Einwilligung",
  ])
    for (const around of dialog(title))
      for (const text of ["Accept", "Save", "Allow", "I agree"]) assert.equal(consents(text, around), 0, `${title}: ${text}`);
});

test("only the title of a dialog makes it about cookies", () => {
  const dialog = (attrs, ...inside) => (b) => h("div", { role: "dialog", ...attrs }, ...inside, b);
  const body = h("p", {}, "By continuing you agree to our privacy notice and our use of cookies.");
  for (const [name, around] of Object.entries({
    label: dialog({ "aria-label": "Your cookie settings" }, body),
    heading: dialog({}, h("h2", {}, "We use cookies"), body),
    "labelled by": dialog({ "aria-labelledby": "t" }, h("p", { id: "t" }, "Jouw cookie-instellingen"), body),
  })) {
    assert.equal(consents("Accept", around), CONSENT, name);
    for (const text of ["Place your order", "Log in", "Pay €12"]) assert.equal(consents(text, around), GUARD, `${name}: ${text}`);
  }
  for (const text of ["Place your order", "Log in", "Pay €12"]) {
    assert.equal(consents(text, dialog({}, h("h2", {}, "Almost there"), body)), GUARD, text);
    for (const attrs of [{ class: "privacy" }, { id: "app", class: "has-consent" }, { class: "cookie-notice" }, { id: "consent" }])
      assert.equal(consents(text, (b) => h("div", attrs, body, b)), GUARD, `${text} in ${JSON.stringify(attrs)}`);
  }
  // The same words elsewhere are an ordinary button.
  for (const around of [
    dialog({}, h("h2", {}, "Invitation from Ann"), body),
    dialog({ "aria-label": "Privacy settings" }, body),
    dialog({ class: "cookie-dialog" }, body),
    (b) => h("div", { class: "consent privacy gdpr cookies" }, body, b),
    (b) => h("div", { id: "app", class: "has-consent" }, body, b),
  ])
    assert.equal(consents("Accept", around), 0);
  // A name on something around the whole page says nothing either.
  const titled = { role: "dialog", "aria-label": "Cookie settings" };
  assert.equal(consents("Accept", (b) => h("div", titled, h("main", {}, "The page"), b)), 0);
  assert.equal(consents("Accept", (b) => h("main", titled, body, b)), 0);
  assert.equal(consents(h("a", { href: "/cookies" }, "Manage cookies"), (b) => h("div", titled, b)), 0);
  const tick = h("label", {}, h("input", { type: "checkbox" }), "Accept marketing");
  tick.control = tick.children[0];
  assert.equal(consents(tick, (b) => h("div", titled, b)), 0);
});

test("a button waits for the user when anything private could be around it", () => {
  const input = (attrs, box) => at(box ?? [0, 300, 200, 30], h("input", attrs));
  const frame = (attrs, size = [300, 60]) => at([0, 300, ...size], h("iframe", attrs));
  const risks = {
    password: () => input({ type: "password" }),
    "named password": () => input({ name: "txtPass" }),
    "card number": () => input({ "aria-label": "Card number" }),
    "one-time code": () => input({ placeholder: "Enter the code we sent you" }),
    "card frame by title": () => frame({ title: "Secure card payment input frame", src: "https://js.test/v3" }),
    "card frame by host": () => frame({ src: "https://js.stripe.com/v3/x" }),
    "card frame by name": () => frame({ name: "pay-iframe", src: "https://x.test/" }),
    "field of a stranger": () => frame({ src: "https://x.test/f" }),
    "closed component": () => at([0, 300, 200, 40], h("my-field", {})),
  };
  const press = {
    button: () => h("button", {}, "Continue"),
    "plain button": () => h("button", { type: "button" }, "Continue"),
    submit: () => h("input", { type: "submit", value: "Continue" }),
    role: () => h("div", { role: "button" }, "Continue"),
    script: () => h("div", { onclick: "go()" }, h("span", {}, "Continue")),
    link: () => h("a", { href: "#" }, "Continue"),
    "link on the page": () => h("a", { href: "#next" }, "Continue"),
  };
  const remember = () => h("label", {}, h("input", { type: "checkbox" }), "Remember me");
  const user = () => input({ "aria-label": "E-mail" }, [0, 200, 200, 30]);
  const search = () => h("header", {}, input({ type: "search", name: "q" }, [0, 100, 200, 30]), h("a", { href: "/login" }, "Sign in"));
  const layout = {
    "one form": (r, b) => [h("form", {}, user(), r, b)],
    "one box": (r, b) => [h("div", {}, user(), r, b)],
    "button beside a checkbox": (r, b) => [h("div", {}, user(), r, h("div", {}, remember(), b))],
    "fields and buttons apart": (r, b) => [h("section", {}, h("div", {}, h("p", {}, r)), h("div", {}, h("p", {}, b)))],
    "button outside the form": (r, b) => [h("div", {}, h("form", {}, user(), r), b)],
    "form around the button only": (r, b) => [h("div", {}, r, h("form", {}, b))],
    "directly in the page": (r, b) => [r, b],
    "in the main part": (r, b) => [search(), h("main", {}, h("h1", {}, "Last step"), r, h("div", {}, b))],
    "in a shadow tree": (r, b) => [at([0, 0, 600, 600], h("my-app", {})).attachShadow(h("div", {}, r, b))],
  };
  const guard = (children, purpose = "Press") => {
    const p = page(children);
    const { flags } = p.hit(purpose, 5, 5).Ok.target;
    return flags & GUARD;
  };
  const spot = (el) => at([0, 0, 90, 30], el);
  let cases = 0;
  for (const [risk, r] of Object.entries(risks))
    for (const [kind, b] of Object.entries(press))
      for (const [where, put] of Object.entries(layout)) {
        const button = b();
        assert.ok(guard(put(r(), spot(button))), `${risk}, ${kind}, ${where}`);
        const other = b();
        const p = page(put(r(), spot(other)));
        p.doc.activeElement = other;
        if (!other.shadowRoot && where !== "in a shadow tree")
          assert.ok(p.hit("Keyboard", 5, 5).Ok.target.flags & GUARD, `${risk}, ${kind}, ${where} by key`);
        cases++;
      }
  assert.equal(cases, 9 * 7 * 9);

  // A saved card leaves nothing to fill in. The words on the button do it.
  for (const text of [
    "Pay", "Pay € 12", "Place order", "Buy now", "Sign in", "Log in", "Confirm", "Order",
    "Betalen", "Bestelling plaatsen", "Inloggen", "Bevestigen", "Jetzt kaufen", "Anmelden",
    "Bestätigen", "Payer", "Se connecter", "Commander", "Pagar", "Iniciar sesión", "Comprar",
    "Accedi", "Zaloguj się", "Zapłać", "Logga in", "Giriş yap", "Войти", "Оплатить заказ",
    "登录", "支付", "ログイン", "購入する", "로그인", "결제하기",
  ])
    for (const [kind, b] of Object.entries(press)) {
      const button = b();
      if (kind === "submit") button.attrs.value = button.value = text;
      else button.childNodes = [{ nodeType: 3, data: text }];
      assert.ok(guard([h("main", {}, "Visa 1234", spot(button))]), `${text}, ${kind}`);
    }
});

test("search, filters, menus and cookie choices never wait", () => {
  const spot = (el) => at([0, 0, 90, 30], el);
  const field = (attrs) => at([0, 200, 200, 30], h("input", attrs));
  const button = (text, attrs = {}) => spot(h("button", attrs, text));
  const ad = () => at([0, 400, 728, 90], h("iframe", { src: "https://ads.test/1", title: "Advertisement" }));
  const tall = () => at([0, 400, 300, 600], h("iframe", { src: "https://ads.test/2" }));
  const hidden = () => Object.assign(h("div", {}, at([0, 0, 0, 0], h("input", { type: "password" })), at([0, 0, 0, 0], h("iframe", { src: "https://js.stripe.com/v3" }))));
  const bar = (...c) => h("header", {}, ...c, h("button", {}, "Log in"));
  for (const [name, children] of Object.entries({
    search: [h("form", {}, field({ type: "search" }), button("Search"))],
    "search in a bar": [bar(field({ name: "q" }), button("Search"))],
    filters: [h("form", {}, h("h2", {}, "Filter orders"), h("label", {}, h("input", { type: "checkbox" }), "Blue"), h("select", { "aria-label": "Sort order" }), button("Apply"))],
    newsletter: [h("div", {}, field({ type: "email", name: "email" }), button("Keep me posted"))],
    menu: [bar(field({ name: "q" })), h("main", {}, "Text", button("Menu"))],
    "more beside advertisements": [bar(), h("main", {}, h("div", {}, h("ul", {}, h("li", {}, "News")), button("Load more")), ad(), tall())],
    "page with a closed sign-in": [hidden(), h("main", {}, h("p", {}, "News"), button("Load more"))],
    "cookie banner on a sign-in page": [h("form", {}, field({ type: "password" })), h("div", { id: "onetrust-pc-sdk" }, "We use cookies", button("Confirm my choices", { class: "save-preference-btn-handler" }))],
    "order in another sense": [h("main", {}, button("Orders")), h("p", {}, "Sort order")],
    component: [h("div", {}, h("fancy-icon", {}), h("fancy-text", {}, "Hello"), button("Next slide"))],
  })) {
    assert.equal(page(children).hit("Press", 5, 5).Ok.target.flags & (GUARD | SECRET), 0, name);
  }
});

test("text only goes into a field that is known to be ordinary", () => {
  const flags = (field, setup) => {
    const p = page([at([0, 0, 90, 30], field)]);
    setup?.(p, field);
    p.doc.activeElement = field;
    return p.hit("Keyboard", 5, 5).Ok.target.flags & (SECRET | ORDINARY | UNKNOWN);
  };
  const input = (attrs) => h("input", attrs);
  for (const attrs of [
    { type: "search" }, { name: "q" }, { name: "email" }, { type: "tel", autocomplete: "tel" },
    { "aria-label": "First name" }, { placeholder: "City" }, { name: "post_code" }, { name: "zipcode" },
    { name: "promo-code" }, { "aria-label": "Kortingscode" }, { type: "number", name: "quantity" },
    { type: "date", name: "arrival" }, { type: "checkbox" }, { type: "range" }, { name: "keywords" }, { name: "first_name" }, { name: "emailAddress" },
  ])
    assert.equal(flags(input(attrs)), ORDINARY, JSON.stringify(attrs));
  assert.equal(flags(h("select", { "aria-label": "Sort by" })), ORDINARY);
  assert.equal(flags(h("div", { contenteditable: "", "aria-label": "Message" })), ORDINARY);
  // Nothing says what these are for.
  for (const attrs of [{}, { name: "field1" }, { type: "tel", name: "f7" }, { id: ":r3:" }, { "aria-label": "Number" }, { name: "input_2" }])
    assert.equal(flags(input(attrs)), UNKNOWN, JSON.stringify(attrs));
  for (const name of ["month", "jaar", "", "select1"])
    assert.equal(flags(h("select", { name })), UNKNOWN, name);
  // And these are private by any of their names, whatever the markup.
  const names = [
    "wp-pass", "txtPass", "userpass", "cc", "exp", "expdate", "exp_month", "card_expiry_year", "api_key",
    "Enter the code we sent you", "Recovery code", "Kodeord", "Şifre", "API key", "Code", "Kod", "Authenticator app",
    "PIN", "Access token", "Kaartnummer", "Gültig bis", "セキュリティコード", "验证码",
  ];
  const ways = {
    name: (n) => input({ name: n }),
    id: (n) => input({ id: n, name: "field1" }),
    "aria-label": (n) => input({ "aria-label": n }),
    placeholder: (n) => input({ placeholder: n, name: "email" }),
    title: (n) => input({ title: n }),
    label: (n) => Object.assign(input({ name: "x" }), { labels: [h("label", {}, n)] }),
    textarea: (n) => h("textarea", { name: n }),
    select: (n) => h("select", { name: n }),
    editor: (n) => h("div", { contenteditable: "", "aria-label": n }),
  };
  for (const n of names)
    for (const [way, make] of Object.entries(ways)) assert.equal(flags(make(n)), SECRET, `${n} by ${way}`);

  // Focus on something that can't have it means a closed tree holds it.
  for (const tag of ["div", "section", "my-field"]) {
    const host = h(tag, {});
    const button = at([0, 100, 90, 30], h("button", {}, "Continue"));
    const p = page([h("div", {}, at([0, 0, 200, 40], host), button)]);
    p.doc.activeElement = host;
    assert.ok(p.hit("Keyboard", 5, 5).Ok.target.flags & SECRET, tag);
    // The button beside it waits from then on.
    assert.ok(p.hit("Press", 5, 105).Ok.target.flags & GUARD, tag);
  }
  // In another pane the same field has to be known as well.
  const a = page([at([0, 0, 90, 30], input({ "aria-label": "Note" }))]);
  a.doc.activeElement = a.doc.body.children[0];
  const source = a.hit("Keyboard", 0, 0).Ok.target;
  const b = page([at([0, 0, 90, 30], input({ "aria-label": "Note", name: "otp" }))]);
  assert.equal(b.hit("Keyboard", 0, 0, source).Err, "Sensitive");
});

test("a click on a block never lands on a control inside it", () => {
  // The words "Male Female" and two options. In the other page the same spot
  // in that block is on one of them.
  const choice = (left, name) => at([left, 20, 60, 20], h("label", {}, h("input", { type: "radio" }), name));
  const make = (left) =>
    page([box(at([0, 0, 400, 60], h("div", { "data-testid": "kind" }, choice(left, "Male"), choice(left + 100, "Female"))))]);
  const source = make(0).hit("Press", 220, 30).Ok.target;
  assert.ok(source.flags & 128);
  const found = make(200).hit("Press", 1, 1, source);
  const x = (found.Ok?.at.x * 1000) / 65535;
  assert.ok(!found.Ok || x < 200 || (x > 260 && x < 300) || x > 360, String(x));
  // Filled from edge to edge, there is no spot left.
  const full = page([box(at([0, 0, 400, 60], h("div", { "data-testid": "kind" },
    at([0, 0, 200, 60], h("label", {}, h("input", { type: "radio" }), "Male")),
    at([200, 0, 200, 60], h("label", {}, h("input", { type: "radio" }), "Female")))))]);
  assert.ok(full.hit("Press", 1, 1, source).Err);
  // A link with a button in it, where that button covers the spot.
  const card = (left) => page([box(at([0, 0, 400, 60], h("a", { href: "/one" }, "One", at([left, 0, 200, 60], h("span", { role: "checkbox" }, "Save")))))]);
  const link = card(200).hit("Press", 100, 30).Ok.target;
  const there = card(0).hit("Press", 1, 1, link).Ok;
  assert.ok((there.at.x * 1000) / 65535 > 199);
});

test("a button answers for everything that was filled in with it", () => {
  const input = (name, value) => Object.assign(h("input", { name, "aria-label": name }), { value });
  const list = (i) => Object.assign(h("select", { "aria-label": "Size" }), {
    options: ["S", "L"].map((textContent) => ({ textContent })), selectedIndex: i,
  });
  const tick = (checked) => Object.assign(h("input", { type: "checkbox" }), { checked });
  const spot = (el) => at([0, 0, 90, 30], el);
  const near = () => h("p", {}, "You can still change all of this later on.");
  const layouts = {
    form: (fields) => h("form", {}, h("div", {}, ...fields), h("div", {}, near(), spot(h("button", {}, "Next")))),
    "no form": (fields) => h("section", {}, h("div", {}, ...fields), h("div", {}, near(), spot(h("button", {}, "Next")))),
    script: (fields) => h("section", {}, h("div", {}, ...fields), h("div", {}, near(), spot(h("div", { onclick: "go()" }, "Next")))),
    "link on the page": (fields) => h("form", {}, h("div", {}, ...fields), h("div", {}, near(), spot(h("a", { href: "#next" }, "Next")))),
    "menu item": (fields) => h("form", {}, h("div", {}, ...fields), h("div", {}, near(), spot(h("span", { role: "menuitem" }, "Next")))),
  };
  const filled = {
    "a name": [() => [input("city", "Delft")], () => [input("city", "")]],
    "one of two": [() => [input("city", "Delft"), input("street", "A")], () => [input("city", "Delft"), input("street", "")]],
    "a choice": [() => [input("city", ""), list(0)], () => [input("city", ""), list(1)]],
    "a tick": [() => [input("city", ""), tick(true)], () => [input("city", ""), tick(false)]],
    "an unknown field": [() => [input("field1", "x")], () => [input("field1", "x")]],
  };
  for (const [where, put] of Object.entries(layouts))
    for (const [what, [mine, theirs]] of Object.entries(filled)) {
      const source = page([h("main", {}, put(mine()))]).hit("Press", 5, 5).Ok.target;
      const other = page([h("main", {}, put(theirs()))]).hit("Press", 1, 1, source);
      assert.equal(other.Err, "Control", `${what}, ${where}`);
      if (what === "an unknown field") continue;
      assert.ok(page([h("main", {}, put(mine()))]).hit("Press", 1, 1, source).Ok, `${what}, ${where}`);
    }
});

// Each of these pairs is a page and the same one about something else. What
// was pressed in the first has no place in the second.
const spot = (el) => at([0, 0, 90, 30], el);
const option = (name, on) => h("div", { role: "option", "aria-selected": String(on) }, name);
const ticked = (name, on) =>
  h("tr", {}, h("td", {}, Object.assign(at([0, 200, 20, 20], h("input", { type: "checkbox" })), { checked: on })), h("td", {}, name));
const abouts = {
  "the text of a dialog with a long line below it": (n) =>
    h("div", { role: "dialog" }, h("p", {}, `Delete ${n}?`),
      h("footer", {}, "You can't undo this action afterwards.", spot(h("button", {}, "Delete")))),
  "a dialog with much more in it": (n) =>
    h("dialog", {}, h("p", {}, `Delete ${n}?`), h("p", {}, "Read this. ".repeat(200)),
      h("div", {}, h("p", {}, "You can't undo this action afterwards."), spot(h("button", {}, "Delete")))),
  "a name above the block with the button": (n) =>
    h("div", {}, h("div", {}, h("b", {}, n)),
      h("div", {}, h("p", {}, "This removes the project and all its files."), spot(h("button", {}, "Delete project")))),
  "what a button shows itself": (n) =>
    h("div", {}, spot(h("button", { "aria-label": "Remove" }, `${n} ✕`))),
  "the chosen item in a list": (n) =>
    h("div", {}, h("div", {}, option("Alpha", n === "Alpha"), option("Beta", n === "Beta")), spot(h("button", {}, "Delete"))),
  "the chosen row far away from a toolbar": (n) =>
    h("div", {}, h("div", {}, "Tools for everything that you select", spot(h("button", {}, "Delete"))), h("p", {}, "Text. ".repeat(300)),
      h("table", {}, ticked("Alpha", n === "Alpha"), ticked("Beta", n === "Beta"))),
  "the chosen item far away from a toolbar": (n) =>
    h("div", {}, h("div", {}, "Tools for everything that you select", spot(h("button", {}, "Delete"))), h("p", {}, "Text. ".repeat(300)),
      h("div", {}, option("Alpha", n === "Alpha"), option("Beta", n === "Beta"))),
  "a switch in a card": (n) =>
    h("div", {}, h("b", { role: "radio", "aria-checked": String(n === "Alpha") }, "All files"), h("p", {}, "Choose what should go away here."), spot(h("button", {}, "Delete"))),
};

test("a button belongs to all of its dialog or card, and to what is selected", () => {
  for (const [name, make] of Object.entries(abouts)) {
    const source = page([h("main", {}, make("Beta"))]).hit("Press", 5, 5).Ok.target;
    assert.ok(page([h("main", {}, make("Beta"))]).hit("Press", 1, 1, source).Ok, name);
    assert.equal(page([h("main", {}, make("Alpha"))]).hit("Press", 1, 1, source).Err, "Control", name);
  }
});

test("a key in a list belongs to the item that is chosen there", () => {
  const make = (on) => {
    const list = spot(h("div", { role: "listbox", tabindex: "0", "aria-label": "Projects" }, option("Alpha", on === "Alpha"), option("Beta", on === "Beta")));
    const p = page([h("main", {}, list)]);
    p.doc.activeElement = list;
    return p;
  };
  const source = make("Beta").hit("Keyboard", 0, 0).Ok.target;
  assert.ok(make("Beta").hit("Keyboard", 0, 0, source).Ok);
  assert.equal(make("Alpha").hit("Keyboard", 0, 0, source).Err, "Control");
  // And text for a contact belongs to the one that is open.
  const chat = (on, suggests) => {
    const field = at([0, 300, 90, 30], h("input", { "aria-label": "Message", ...suggests }));
    const p = page([h("main", {}, h("p", {}, "Text. ".repeat(300)), h("div", {}, option("Alice", on === "Alice"), option("Bob", on === "Bob")), h("p", {}, "Text. ".repeat(300)), h("div", {}, "Everyone here can read what you write", field))]);
    p.doc.activeElement = field;
    return p;
  };
  const bob = chat("Bob").hit("Keyboard", 0, 0).Ok.target;
  assert.ok(chat("Bob").hit("Keyboard", 0, 0, bob).Ok);
  assert.equal(chat("Alice").hit("Keyboard", 0, 0, bob).Err, "Control");
  // What a field suggests comes at another moment in each engine.
  const search = chat("Bob", { role: "combobox" }).hit("Keyboard", 0, 0).Ok.target;
  assert.ok(chat("Alice", { role: "combobox" }).hit("Keyboard", 0, 0, search).Ok);
});

test("what was read around a field is read again after anything but a key", () => {
  const make = () => {
    const name = { nodeType: 3, data: "Bob" };
    const head = h("h2", {});
    head.childNodes = [name];
    const line = { nodeType: 3, data: "Writing to Bob" };
    const field = at([0, 0, 90, 30], h("input", { "aria-label": "Message" }));
    const about = h("p", {});
    about.childNodes = [line];
    const p = page([h("main", {}, h("div", {}, about, field), at([0, 100, 90, 30], h("button", {}, "Alice")))]);
    p.doc.activeElement = field;
    return { ...p, line };
  };
  for (const purpose of ["Press", "Hover", "ScrollY", "Viewport"]) {
    const a = make(), b = make();
    const bob = a.hit("Keyboard", 0, 0).Ok.target;
    assert.ok(b.hit("Keyboard", 0, 0, bob).Ok);
    a.ask(purpose, 5, 105);
    a.line.data = "Writing to Alice";
    const alice = a.hit("Keyboard", 0, 0).Ok.target;
    assert.notDeepEqual(alice.context, bob.context, purpose);
    // The other page missed that click. It still shows Bob.
    assert.equal(b.hit("Keyboard", 0, 0, alice).Err, "Control", purpose);
  }
});

test("a press without a word about what is around it finds nothing", () => {
  const make = () => page([h("main", {}, "Beta", spot(h("button", {}, "Dim")))]);
  const { context, ...target } = make().hit("Press", 5, 5).Ok.target;
  assert.ok(make().hit("Press", 1, 1, { ...target, context }).Ok);
  assert.equal(make().hit("Press", 1, 1, target).Err, "Control");
  assert.ok(make().hit("Hover", 1, 1, target).Ok);
});

test("more than can be read is never the same", () => {
  const make = (tail) => page([h("main", {}, h("dialog", {}, h("p", {}, "Read this. ".repeat(2000) + tail), spot(h("button", {}, "Delete"))))]);
  const source = make("Beta").hit("Press", 5, 5).Ok.target;
  assert.equal(make("Beta").hit("Press", 1, 1, source).Err, "Control");
  const many = () => page([h("main", {}, h("dialog", {}, ...Array.from({ length: 60100 }, () => h("i", {})), spot(h("button", {}, "Delete"))))]);
  const large = many().hit("Press", 5, 5).Ok.target;
  assert.equal(many().hit("Press", 1, 1, large).Err, "Control");
});

test("paying and signing in wait for the user, also without a button or a field", () => {
  const flags = (...children) => page([h("main", {}, ...children)]).hit("Press", 5, 5).Ok.target.flags & GUARD;
  const link = (attrs, text) => spot(h("a", attrs, text));
  for (const [name, children] of Object.entries({
    "a link that sends a form": [link({ href: "/orders/1/pay", "data-method": "post" }, "Pay now")],
    "a link to pay": [link({ href: "/pay?order=5" }, "Pay now")],
    "a link that only leads there": [link({ href: "/orders/5/pay" }, "Continue")],
    "a link to sign in": [link({ href: "/in" }, "Log in")],
    "a bare yes": [h("h2", {}, "Confirm your payment"), spot(h("button", {}, "Yes"))],
    "a heading further up": [h("h1", {}, "Confirm and pay"), h("p", {}, "You have two items."), h("div", {}, spot(h("button", {}, "Continue")))],
    "a dialog by its name": [h("div", { role: "dialog", "aria-label": "Place your order" }, h("p", {}, "Two items"), spot(h("button", {}, "Yes")))],
    "another account": [h("h2", {}, "Log in"), spot(h("button", {}, "Continue with Google"))],
    "only another account": [spot(h("button", {}, "Continue with Google"))],
    "a picture": [spot(h("input", { type: "image", alt: "Pay now" }))],
    "a long label": [spot(h("button", {}, "Yes, this is what I want to do. ".repeat(5)))],
    "what it shows": [spot(h("button", { "aria-label": "Continue" }, "Pay now"))],
    ...Object.fromEntries(
      ["Subscribe", "Book now", "Reserve", "Upgrade", "Book", "Abonneer", "Nu boeken", "Reserveren", "Jetzt buchen", "S'abonner", "Sign up"]
        .map((text) => [text, [spot(h("button", {}, text))]]),
    ),
  }))
    assert.ok(flags(...children), name);
  for (const [name, children] of Object.entries({
    "a headline": [link({ href: "/news/pay-rise-for-nurses" }, "Nurses get more")],
    "a link beside a password": [h("form", {}, at([0, 300, 90, 30], h("input", { type: "password" })), link({ href: "/forgot" }, "Forgot?"))],
    "a card with much to read": [link({ href: "/news/1" }, "A long story about the weather in the mountains. ".repeat(5))],
    "a heading after it": [spot(h("button", {}, "More")), h("h2", {}, "Log in")],
    "another heading in between": [h("h2", {}, "Log in"), h("h2", {}, "News"), spot(h("button", {}, "More"))],
  }))
    assert.equal(flags(...children), 0, name);
});

test("an unknown word, an id or a loose word beside it doesn't make a field known", () => {
  const SHARED = 256, KEPT = 1 | 512;
  const flags = (field, ...beside) => {
    const p = page([h("div", {}, ...beside, at([0, 0, 90, 30], field))]);
    p.doc.activeElement = field;
    return p.hit("Keyboard", 5, 5).Ok.target.flags & (SHARED | KEPT);
  };
  for (const name of [
    "Recovery phrase", "Security answer", "Memorable word", "Passport number", "Verification number",
    "Mother's maiden name", "Clave", "Favourite teacher", "Reference", "Number shown on your phone", "Nummer op de brief",
  ])
    for (const attrs of [{ "aria-label": name }, { placeholder: name }, { name: name.replace(/\W+/g, "_") }, { title: name }])
      assert.ok(flags(h("input", attrs)) & KEPT, `${name}: ${JSON.stringify(attrs)}`);
  for (const id of ["mat-input-3", "headlessui-input-:r3:", "ctl00_MainContent_TextBox1", "search", "email"])
    for (const word of ["PIN", "Wachtwoord", ""])
      assert.ok(flags(h("input", { id }), h("span", {}, word)) & KEPT, `${id} beside ${word}`);
  for (const name of [
    "Search", "Search for products, brands and more", "Zoeken", "First name", "Your full name", "E-mail address", "City", "Postcode",
    "Write a message to Bob", "Comment", "Title", "Company name", "Plaats", "Betreff", "Onderwerp", "Phone number", "firstName", "user_email",
  ])
    assert.equal(flags(h("input", { "aria-label": name })), SHARED, name);
});

test("a picture that sticks out of its link belongs to the link", () => {
  const link = at([20, 100, 60, 20], h("a", { href: "/one" }, at([20, 40, 200, 140], h("img", { src: "/a.png" }))));
  const { area } = page([h("main", {}, link)]).hit("Press", 150, 50).Ok;
  assert.deepEqual(area.map((v) => Math.round((v * 1000) / 65535)), [20, 40, 200, 140]);
});

test("saving cookie choices needs the same switches, and accepting all doesn't", () => {
  const toggles = {
    "a class": (on) => h("span", { class: `toggle ${on ? "is-on" : ""}` }),
    "aria-checked": (on) => h("span", { role: "switch", "aria-checked": String(on) }),
    "a checkbox": (on) => Object.assign(at([0, 200, 20, 20], h("input", { type: "checkbox" })), { checked: on }),
  };
  const make = (text, toggle, on) =>
    page([h("div", { role: "dialog", "aria-label": "Cookie settings" }, h("section", {}, h("p", {}, "Marketing. ".repeat(20)), toggle(on)),
      h("div", {}, h("p", {}, "You can change this at any time, as often as you like."), at([0, 0, 90, 30], h("button", {}, text))))]);
  for (const [name, toggle] of Object.entries(toggles))
    for (const text of ["Save my choices", "Selectie toestaan", "Auswahl speichern", "Confirm my choices", "Accept all", "Alles weigeren"]) {
      const source = make(text, toggle, true).hit("Press", 5, 5).Ok.target;
      assert.ok(source.flags & CONSENT, text);
      assert.ok(make(text, toggle, true).hit("Press", 1, 1, source).Ok, `${name}: ${text}`);
      const other = make(text, toggle, false).hit("Press", 1, 1, source);
      assert.equal(!!other.Ok, /all|Alles/.test(text), `${name}: ${text}`);
    }
});

test("a wheel never turns a field that has focus", () => {
  const make = (field) => {
    const el = at([0, 0, 90, 90], field);
    const p = page([h("main", {}, "Text", el)]);
    return { ...p, el };
  };
  for (const field of [() => h("input", { type: "number" }), () => h("input", { type: "range" }), () => h("select", {}), () => h("div", { role: "spinbutton", tabindex: "0" })]) {
    const source = make(field()).hit("ScrollY", 5, 5).Ok.target;
    const other = make(field());
    assert.ok(other.hit("ScrollY", 5, 5, source).Ok);
    other.doc.activeElement = other.el;
    assert.equal(other.hit("ScrollY", 5, 5, source).Err, "Sensitive");
    // Lining up the page is not a wheel, and elsewhere a wheel is fine.
    assert.ok(other.hit("AlignY", 5, 5, { ...source, offset: 0 }).Ok);
    other.el.box = [0, 500, 90, 90];
    assert.ok(other.hit("ScrollY", 5, 5, source).Ok);
  }
});

test("a press that something slid under never reaches the page", () => {
  const make = () => {
    const accept = at([0, 0, 90, 30], h("button", {}, "Accept all")), reject = at([0, 50, 90, 30], h("button", {}, "Reject all"));
    const p = page([h("div", { role: "dialog", "aria-label": "Cookie settings" }, accept, reject)]);
    const heard = {};
    p.view.addEventListener = (type, listener) => (heard[type] ??= []).push(listener);
    let clock = 100;
    p.view.performance = { now: () => clock };
    const send = (type, target, x, y, more) => {
      const event = { type, isTrusted: true, clientX: x, clientY: y, timeStamp: (clock += 5), cancelable: true, stopped: false,
        composedPath: () => [target], preventDefault() {}, stopImmediatePropagation() { this.stopped = true; }, ...more };
      for (const listener of heard[type] ?? []) listener(event);
      return !event.stopped;
    };
    const click = (target, x, y) => ["pointerdown", "mousedown", "pointerup", "mouseup", "click"].map((type) => send(type, target, x, y));
    return { ...p, accept, reject, click, send, later: (ms) => (clock += ms), landed: () => p.hit("Release", 0, 0).Err };
  };
  const source = make().hit("Press", 5, 5).Ok.target;
  const all = (value) => [value, value, value, value, value];
  // It arrives where it was meant to go.
  let p = make();
  assert.ok(p.hit("Press", 1, 1, source).Ok);
  assert.equal(p.landed(), "Interrupted");
  assert.deepEqual(p.click(p.accept, 5, 5), all(true));
  assert.equal(p.landed(), "Paused");
  // The dialog moved, and another button is there now.
  p = make();
  assert.ok(p.hit("Press", 1, 1, source).Ok);
  assert.deepEqual(p.click(p.reject, 5, 5), all(false));
  assert.equal(p.landed(), "Layout");
  // That was all. The next click is the user's own.
  assert.deepEqual(p.click(p.reject, 5, 55), all(true));
  // A press that came out somewhere else is the same press.
  for (const [x, y] of [[45, 65], [10, 52], [8, 5]]) {
    p = make();
    assert.ok(p.hit("Press", 1, 1, source).Ok);
    assert.deepEqual(p.click(p.reject, x, y), all(false));
    assert.equal(p.landed(), "Layout");
  }
  // One long after that is not, nor one after a question about this page.
  p = make();
  assert.ok(p.hit("Press", 1, 1, source).Ok);
  p.later(6000);
  assert.deepEqual(p.click(p.reject, 45, 65), all(true));
  p = make();
  assert.ok(p.hit("Press", 1, 1, source).Ok);
  p.hit("Press", 5, 55);
  assert.deepEqual(p.click(p.reject, 5, 5), all(true));
  // A script of the page can't use it up.
  p = make();
  assert.ok(p.hit("Press", 1, 1, source).Ok);
  p.send("pointerdown", p.accept, 5, 5, { isTrusted: false });
  assert.deepEqual(p.click(p.reject, 5, 5), all(false));
  // The same button says something else by now.
  for (const say of [(b) => (b.childNodes[0].data = "Delete account"), (b) => (b.attrs["aria-label"] = "Delete account")]) {
    p = make();
    assert.ok(p.hit("Press", 1, 1, source).Ok);
    say(p.accept);
    assert.deepEqual(p.click(p.accept, 5, 5), all(false));
    assert.equal(p.landed(), "Layout");
  }
  // A finger clicks when it is up again. What is there then counts too.
  const touch = { pointerType: "touch" };
  const tap = (p, later, click = later, x = 5, y = 5) => {
    const first = ["pointerdown", "touchstart", "pointerup", "touchend"].map((type) => p.send(type, p.accept, x, y, touch));
    const waits = p.landed();
    return [first, waits, ["mousedown", "mouseup"].map((type) => p.send(type, later, x, y)), p.send("click", click, x, y, { detail: 1 })];
  };
  p = make();
  assert.ok(p.hit("Press", 1, 1, source).Ok);
  assert.deepEqual(tap(p, p.accept), [[true, true, true, true], "Interrupted", [true, true], true]);
  assert.equal(p.landed(), "Paused");
  p = make();
  assert.ok(p.hit("Press", 1, 1, source).Ok);
  assert.deepEqual(tap(p, p.reject).slice(2), [[false, false], false]);
  assert.equal(p.landed(), "Layout");
  p = make();
  assert.ok(p.hit("Press", 1, 1, source).Ok);
  assert.deepEqual(tap(p, p.accept, p.reject).slice(2), [[true, true], false]);
  assert.equal(p.landed(), "Layout");
  // It did its work on the first touch and is gone. What was under it gets
  // nothing, and the press is not made again.
  p = make();
  assert.ok(p.hit("Press", 1, 1, source).Ok);
  p.send("pointerdown", p.accept, 5, 5, touch);
  p.accept.box = [0, 0, 0, 0];
  assert.equal(p.send("mousedown", p.reject, 5, 5), false);
  assert.equal(p.landed(), "Paused");
  // A finger that only held on clicks nothing, and a key has no place.
  p = make();
  assert.ok(p.hit("Press", 1, 1, source).Ok);
  for (const type of ["pointerdown", "pointerup"]) p.send(type, p.accept, 5, 5, touch);
  p.later(500);
  assert.equal(p.landed(), "Paused");
  assert.equal(p.send("click", p.reject, 5, 5, { detail: 0 }), true);
});

// What the reviewers pressed with a dialog that only mentions cookies.
const lookalikes = {
  "terms and cookie policy": [{ "aria-label": "Updates to our Terms of Service and Cookie Policy" }, "I agree"],
  "voorwaarden en cookiebeleid": [{ "aria-label": "Algemene voorwaarden en cookiebeleid" }, "Akkoord"],
  "términos y política de cookies": [{ "aria-label": "Términos, privacidad y política de cookies" }, "Acepto"],
  "the last step of a sign-up": [{ "aria-label": "Terms of Use and Cookie Policy" }, "Agree and continue"],
  "a payment mandate": [{ "aria-label": "Payment and cookie settings" }, "Accept"],
  "terms beside cookie settings": [{ "aria-label": "Terms and cookie settings" }, "Accept"],
  "a cookie policy alone": [{ "aria-label": "Cookie policy" }, "OK"],
  "an account": [{ "aria-label": "Delete account and cookie settings" }, "Confirm"],
  "a stale name": [{ "aria-label": "Cookie settings" }, "Yes, confirm", ["h2", "Delete account?"]],
  "a name that disagrees": [{ "aria-label": "Delete account" }, "Accept", ["h2", "We use cookies"]],
  "a hidden heading first": [{}, "Yes, confirm", ["h2", "Cookie settings", true], ["h2", "Delete account?"]],
  "only a hidden heading": [{}, "Accept", ["h2", "Cookie settings", true]],
};
test("a dialog that also mentions cookies is not about them", () => {
  for (const [name, [attrs, text, ...heads]] of Object.entries(lookalikes)) {
    const titles = heads.map(([tag, title, hidden]) => at(hidden ? [0, 0, 0, 0] : [0, 100, 90, 30], h(tag, {}, title)));
    assert.equal(consents(text, (b) => h("div", { role: "dialog", ...attrs }, ...titles, b)) & CONSENT, 0, name);
  }
  // The one inside counts, whether it is named or headed.
  for (const inner of [(b) => h("div", { role: "dialog", "aria-label": "Delete account?" }, b), (b) => h("dialog", {}, h("h3", {}, "Delete account?"), b), (b) => h("div", { role: "alertdialog", "aria-label": "Are you sure?" }, b)])
    assert.equal(consents("Yes, confirm", (b) => h("div", { role: "dialog", "aria-label": "Cookie settings" }, inner(b))) & CONSENT, 0);
  assert.equal(consents("Accept", (b) => h("div", { role: "dialog", "aria-label": "Cookie settings" }, h("div", { role: "dialog" }, b))), CONSENT);
  assert.equal(consents("Accept", (b) => h("div", { role: "dialog" }, at([0, 0, 0, 0], h("h2", {}, "Delete account?")), h("h2", {}, "We use cookies"), b)), CONSENT);
  // A platform has its own sign, whatever its dialog is called.
  assert.equal(consents("Accept", (b) => h("div", { id: "didomi-host" }, h("div", { role: "dialog", "aria-label": "Privacy" }, h("span", { class: "didomi-components-button" }, b)))), CONSENT);
});

test("a choice with a price is a purchase", () => {
  const sourcepoint = { url: "https://cdn.privacy-mgmt.com/index.html?consentUUID=1", parent: {} };
  const dialog = (b) => h("div", { role: "dialog", "aria-label": "Cookie settings" }, b);
  for (const text of ["Ablehnen für 3,99 €", "Accept €12", "Accept $5", "Accept £1", "Reject all 100%", "Accept ¥500", "Accept 5₺", "Accept ＄5",
    "Accept 12 EUR", "Accept EUR12", "Accept USD 5", "Accept 5 CHF", "Accept 9 kr"])
    for (const [around, options] of [[dialog, undefined], [undefined, sourcepoint]]) {
      assert.equal(consents(text, around, options) & CONSENT, 0, text);
      assert.equal(consents(h("button", { "aria-label": "Accept" }, text), around, options) & CONSENT, 0, text);
    }
  assert.equal(consents("Ablehnen", undefined, sourcepoint), CONSENT);
});

test("a page is only lined up once it stands still, and never past its place", () => {
  const [GLIDES, RESTS] = [1024, 2048];
  const make = () => {
    const list = at([0, 0, 200, 200], h("div", { id: "list", style: "" }, h("p", {}, "Text")));
    Object.assign(list, { scrollHeight: 2200, clientHeight: 200, style: { overflowY: "auto" } });
    list.scrollTo = (to) => (list.scrollTop = to.top);
    const p = page([list]);
    let clock = 0;
    const frames = [];
    p.view.performance = { now: () => clock };
    p.view.requestAnimationFrame = (step) => frames.push(step);
    // One frame after the other, with what the page shows in each.
    const play = (count, each = 16) =>
      Array.from({ length: count }, () => {
        clock += each;
        for (const step of frames.splice(0)) step();
        return list.scrollTop;
      });
    return { ...p, list, play };
  };
  const source = make();
  source.list.scrollTop = 500;
  const want = source.hit("MeasureY", 5, 5, source.hit("ScrollY", 5, 5).Ok.target).Ok.target;
  const ask = (p, flags, offset = want.offset) => p.hit("AlignY", 5, 5, { ...want, offset, flags });

  // It has to be at the same place for a few frames first.
  let p = make();
  p.list.scrollTop = 460;
  assert.equal(ask(p, GLIDES | RESTS).Err, "Interrupted");
  p.list.scrollTop = 470;
  p.play(5);
  assert.equal(ask(p, GLIDES | RESTS).Err, "Interrupted");
  p.play(5);
  assert.ok(ask(p, GLIDES | RESTS).Ok);
  assert.equal(p.list.scrollTop, 470);
  let seen = p.play(40);
  assert.ok(seen.every((y, i) => y >= (seen[i - 1] ?? 470) && y <= 500.5), String(seen));
  assert.ok(new Set(seen).size > 5 && Math.abs(seen.at(-1) - 500) < 1);

  // A new place on the way is a longer way, not another start.
  p = make();
  p.list.scrollTop = 400;
  ask(p, GLIDES);
  seen = p.play(4);
  ask(p, GLIDES, Math.round((32767 * 560) / 2000));
  seen = seen.concat(p.play(60));
  assert.ok(seen.every((y, i) => y >= (seen[i - 1] ?? 400)) && Math.abs(seen.at(-1) - 560) < 1);

  // The user goes on scrolling, and that wins.
  p = make();
  p.list.scrollTop = 400;
  ask(p, GLIDES);
  p.play(3);
  p.list.scrollTop += 120;
  const there = p.list.scrollTop;
  assert.ok(p.play(20).every((y) => y === there));

  // Farther than one page is a jump there as well. So is any other question.
  for (const [from, flags] of [[1500, GLIDES], [470, 0]]) {
    p = make();
    p.list.scrollTop = from;
    ask(p, flags);
    assert.ok(Math.abs(p.list.scrollTop - 500) < 1);
  }
});

test("a body that hides what sticks out is not a list of its own", () => {
  const make = (html) => {
    const p = page([at([0, 0, 900, 900], h("p", {}, "Text"))]);
    Object.assign(p.doc.body, { scrollHeight: 900, clientHeight: 300, style: { overflowY: "auto" } });
    Object.assign(p.doc.documentElement, { scrollHeight: 900, clientHeight: 300, style: html });
    return p.hit("ScrollY", 5, 5).Ok.target.keys[0];
  };
  const viewport = page([]).hit("ScrollY", 5, 5).Ok.target.keys[0];
  assert.deepEqual(make({ overflowY: "visible" }), viewport);
  assert.notDeepEqual(make({ overflowY: "hidden" }), viewport);
});
