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
    [h("div", { id }, "Everything for your next trip", at([0, 0, 90, 30], h("button", {}, "Delete order")))],
    { url, parent: {} },
  );
  const first = framed("https://a.test/orders/1").hit("Press", 5, 5).Ok.target;
  for (const url of ["/orders/2", "/orders/1?step=2", "/"])
    assert.equal(framed("https://a.test" + url).hit("Press", 1, 1, first).Err, "Control", url);
  assert.ok(framed("https://a.test/orders/1?utm_source=x").hit("Press", 1, 1, first).Ok);
  // The address of a consent page holds the visit.
  const cookies = framed("https://a.test/cmp?visit=1", "cookie-wall").hit("Press", 5, 5).Ok.target;
  assert.ok(framed("https://a.test/cmp?visit=2", "cookie-wall").hit("Press", 1, 1, cookies).Ok);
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
    newsletter: [h("div", {}, field({ type: "email", name: "email" }), button("Subscribe"))],
    menu: [bar(field({ name: "q" })), h("main", {}, "Text", button("Menu"))],
    "more beside advertisements": [bar(), h("main", {}, h("div", {}, h("ul", {}, h("li", {}, "News")), button("Load more")), ad(), tall())],
    "page with a closed sign-in": [hidden(), h("main", {}, h("p", {}, "News"), button("Load more"))],
    "cookie banner on a sign-in page": [h("form", {}, field({ type: "password" })), h("div", { id: "cookie-banner" }, "We use cookies", button("Confirm my choices"))],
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
    { type: "date", name: "arrival" }, { type: "checkbox" }, { type: "range" }, { name: "keywords" }, { name: "compass" },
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
