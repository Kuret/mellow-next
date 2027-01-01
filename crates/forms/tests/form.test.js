const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const test = require("node:test");
const words = require("../../compare/src/words.json");
const source = readFileSync(__dirname + "/../src/form.js", "utf8");

// The fake DOM counts native reads independently of page expandos. Nothing in
// the fixture loads a browser, a network module or an installed provider.
class Node {
  constructor(...children) {
    this.children = [];
    this.append(...children);
  }
  append(...children) {
    for (const child of children) {
      this.children.push(child);
      child.parent = this;
    }
  }
  get parentElement() { return this.parent instanceof Element ? this.parent : null; }
  getRootNode() { return this.parent?.getRootNode() ?? this; }
  get ownerDocument() {
    const root = this.getRootNode();
    return root.host?.ownerDocument ?? (root instanceof Document ? root : null);
  }
  get isConnected() { return !!this.ownerDocument; }
  remove() {
    this.parent.children.splice(this.parent.children.indexOf(this), 1);
    this.parent = null;
  }
}
class Element extends Node {
  constructor(tag, attrs, ...children) {
    super(...children);
    this.tag = tag;
    this.attrs = attrs;
    this.style = { visibility: "visible", display: "block", opacity: "1" };
    this.rect = { left: 10, top: 10, width: 120, height: 24 };
  }
  get localName() { return this.tag; }
  get shadowRoot() { return this.shadow ?? null; }
  getAttribute(key) { return this.attrs[key] ?? null; }
  hasAttribute(key) { return key in this.attrs; }
  matches(query) { return query === ":disabled" && !!this.disabled; }
  getBoundingClientRect() { return this.rect; }
  get form() {
    if (this.external) return this.external;
    for (let e = this.parentElement; e; e = e.parentElement)
      if (e.tag === "form") return e;
    return null;
  }
}
class HTMLInputElement extends Element {
  constructor(attrs) {
    super("input", attrs);
    this.labels = [];
    this.reads = 0;
    this.writes = [];
    this.events = [];
  }
  get type() { return this.attrs.type || "text"; }
  get disabled() { return "disabled" in this.attrs; }
  get readOnly() { return "readonly" in this.attrs; }
  get minLength() { return Number(this.attrs.minlength ?? -1); }
  get maxLength() { return Number(this.attrs.maxlength ?? -1); }
  get value() {
    this.reads++;
    return this.typed ?? "synthetic-private-marker";
  }
  set value(value) {
    this.writes.push(value);
    this.typed = value;
  }
  dispatchEvent(event) {
    this.events.push(event.type);
    this.onEvent?.(event);
  }
}
function* descendants(root) {
  for (const child of root.children) {
    yield child;
    yield* descendants(child);
  }
}
class Root extends Node {
  get activeElement() { return this.active ?? null; }
  getElementById(id) { return [...descendants(this)].find(e => e.attrs?.id === id); }
  elementFromPoint(x) { return this.cover ?? this.hits.get(x); }
}
class Document extends Root {
  get URL() { return this.url ?? "https://fixture.invalid/start"; }
  get baseURI() { return this.base ?? this.url ?? "https://fixture.invalid/start"; }
  get defaultView() { return this.view; }
  get visibilityState() { return this.visible ?? "visible"; }
  hasFocus() { return this.focus !== false; }
  createTreeWalker(root, mask) {
    const iter = descendants(root);
    return {
      nextNode: () => {
        for (;;) {
          const { value, done } = iter.next();
          if (done) return null;
          if (value instanceof Element ? mask & 1 : mask & 4) return value;
        }
      },
    };
  }
}
const make = Function("mellowWords", "Document", "Node", "Element", "HTMLInputElement",
  source + "\nreturn mellowForms;")(words, Document, Node, Element, HTMLInputElement);
const input = (attrs = {}) => new HTMLInputElement(attrs);
const password = (attrs = {}) => input({ type: "password", ...attrs });
const username = () => input({ autocomplete: "username" });
const form = (...children) => new Element("form", {}, ...children);
function label(text) {
  const part = new Node();
  part.data = part.nodeValue = text;
  return new Element("label", {}, part);
}
function page(...children) {
  const doc = new Document(...children);
  doc.view = {
    document: doc, innerWidth: 1000, innerHeight: 700, Event,
    getComputedStyle: e => e.style,
  };
  function layout(root) {
    root.hits = new Map();
    for (const e of descendants(root)) {
      if (!(e instanceof Element)) continue;
      e.rect.top = 10;
      e.rect.left += root.hits.size / 100;
      root.hits.set(e.rect.left + e.rect.width / 2, e);
      if (e.shadowRoot) {
        layout(e.shadowRoot);
        for (const x of e.shadowRoot.hits.keys()) root.hits.set(x, e);
      }
    }
  }
  layout(doc);
  return { doc, layout, api: make(doc) };
}
function roles(...children) {
  return page(...children).api.scan().forms.map(f => [f.purpose, ...f.fields.map(x => x.role)]);
}

test("untrusted and mixed destinations yield no reports or reads", () => {
  const field = password();
  const group = form(field);
  const { doc, api, layout } = page(group);
  for (const url of ["http://fixture.invalid", "about:blank", "file:///test", "data:,x"]) {
    doc.url = url;
    assert.deepEqual(api.scan().forms, []);
  }
  doc.url = "https://fixture.invalid";
  for (const action of ["http://fixture.invalid", "//other.invalid", "https://fixture.invalid:444",
    "javascript:void(0)", "https://["]) {
    group.attrs.action = action;
    assert.deepEqual(api.scan().forms, []);
  }
  group.attrs.action = "/submit";
  doc.base = "https://other.invalid";
  assert.deepEqual(api.scan().forms, []);
  doc.base = doc.url;
  const submit = new Element("button", { formaction: "//other.invalid" });
  submit.external = group;
  doc.append(submit);
  layout(doc);
  assert.deepEqual(api.scan().forms, []);
  assert.equal(field.reads, 0);
});

test("reports contain bounded hints and opaque identities only", () => {
  const name = input({ type: "email", id: "synthetic-name-marker" });
  const pass = password({ minlength: "10", maxlength: "99", pattern: "synthetic-pattern-marker" });
  const { api, doc } = page(form(name, pass));
  doc.active = name;
  const report = api.scan();
  assert.deepEqual(report, api.scan());
  assert.equal(report.overflow, false);
  assert.ok(report.revision > 0);
  const [group] = report.forms;
  assert.equal(group.purpose, "SignIn");
  assert.equal(group.focused, group.fields[0].id);
  assert.deepEqual(group.fields[1], {
    id: group.fields[1].id, role: "CurrentPassword", min: 10, max: 99, patterned: true,
  });
  assert.doesNotMatch(JSON.stringify(report), /synthetic|fixture|https|ticket|value/i);
  assert.equal(name.reads + pass.reads, 0);
});

test("password stages, translated labels and autocomplete precedence", () => {
  const name = input();
  name.labels.push(label("Gebruikersnaam"));
  const fresh = password();
  fresh.labels.push(label("Neues Passwort"));
  const again = password({ placeholder: "Wachtwoord herhalen" });
  assert.deepEqual(roles(
    form(name), form(password()), form(password(), fresh, again),
    form(username(), password({ autocomplete: "section-a new-password" }),
      password({ autocomplete: "new-password" })),
    form(password({ autocomplete: "current-password", placeholder: "New password" })),
  ), [
    ["Username", "Username"], ["CurrentPassword", "CurrentPassword"],
    ["Change", "CurrentPassword", "NewPassword", "Confirmation"],
    ["NewAccount", "Username", "NewPassword", "Confirmation"],
    ["CurrentPassword", "CurrentPassword"],
  ]);
  const text = label("Nombre de usuario");
  text.attrs.id = "name";
  assert.deepEqual(roles(text, form(input({ "aria-labelledby": "name" }), password())),
    [["SignIn", "Username", "CurrentPassword"]]);
});

test("unwrapped fields share a local parent, never separate containers", () => {
  const pair = new Element("section", {}, username(), password());
  const single = new Element("section", {}, password());
  assert.deepEqual(roles(pair, single),
    [["SignIn", "Username", "CurrentPassword"], ["CurrentPassword", "CurrentPassword"]]);
});

test("open shadow roots retain the inner focus, closed roots remain opaque", () => {
  const host = new Element("x-form", {});
  const pass = password();
  host.shadow = new Root(form(pass));
  host.shadow.host = host;
  host.shadow.active = pass;
  const { doc, api } = page(host);
  doc.active = host;
  const [group] = api.scan().forms;
  assert.equal(group.focused, group.fields[0].id);
  host.shadow = null;
  assert.deepEqual(api.scan().forms, []);
});

test("one-time code rows require evidence beyond length", () => {
  const row = Array.from({ length: 6 }, () => input({ maxlength: "1", inputmode: "numeric" }));
  assert.deepEqual(roles(form(...row)), []);
  row[0].attrs.autocomplete = "one-time-code";
  assert.deepEqual(roles(form(...row)), [["Code", ...Array(6).fill("Code")]]);
  assert.deepEqual(roles(form(input({ "aria-label": "Verificatiecode" }))), [["Code", "Code"]]);
  assert.deepEqual(roles(form(input({ maxlength: "6", inputmode: "numeric" }))), []);
});

test("ambiguous roles, decoys and contradictory constraints fail closed", () => {
  for (const attrs of [
    { type: "search", autocomplete: "username" }, { name: "zoeken", type: "email" },
    { type: "email", placeholder: "Newsletter" }, { autocomplete: "cc-number" },
    { name: "postalCode" }, { placeholder: "Kortingscode" }, { name: "verificationCardCode" },
    { name: "CVV", type: "password" }, { name: "OTP promo code" },
    { type: "text", autocomplete: "current-password" }, { type: "password", autocomplete: "username" },
    { type: "password", minlength: "15", maxlength: "8" }, { type: "password", maxlength: "0" },
  ]) assert.deepEqual(roles(form(input(attrs))), [], JSON.stringify(attrs));
  assert.deepEqual(roles(form(username(), username(), password())), []);
  assert.deepEqual(roles(form(password(), password())), []);
  assert.deepEqual(roles(form(password({ autocomplete: "new-password", minlength: "16" }),
    password({ autocomplete: "new-password", maxlength: "12" }))), []);
});

test("hidden, covered, read-only and disabled fields never qualify", () => {
  for (const attrs of [{ hidden: "" }, { type: "hidden" }, { disabled: "" },
    { readonly: "" }, { "aria-hidden": "true" }, { inert: "" }])
    assert.deepEqual(roles(form(password(attrs))), []);
  const pass = password();
  const group = form(pass);
  const { api, doc } = page(group);
  for (const style of [{ opacity: "0" }, { display: "none" }, { visibility: "hidden" }]) {
    Object.assign(group.style, style);
    assert.deepEqual(api.scan().forms, []);
    group.style = { visibility: "visible", display: "block", opacity: "1" };
  }
  doc.cover = group;
  assert.deepEqual(api.scan().forms, []);
  doc.cover = null;
  pass.rect.width = 0;
  assert.deepEqual(api.scan().forms, []);
});

test("bound both the number of fields inspected and the number of forms", () => {
  const tail = password();
  Object.defineProperty(tail, "type", { get() { assert.fail("past field budget"); } });
  for (const fixture of [
    [form(...Array.from({ length: 2000 }, () => input({ type: "hidden" })), tail)],
    Array.from({ length: 9 }, () => form(password())),
  ]) {
    const report = page(...fixture).api.scan();
    assert.equal(report.overflow, true);
    assert.deepEqual(report.forms, []);
  }
});

test("fallback needs a password beside the unnamed text field", () => {
  assert.deepEqual(roles(form(input())), []);
  assert.deepEqual(roles(form(input(), password())), [["SignIn", "Username", "CurrentPassword"]]);
  assert.deepEqual(roles(form(input({ name: "order" }), password())),
    [["CurrentPassword", "CurrentPassword"]]);
  const news = form(input({ type: "email" }));
  news.attrs.id = "newsletter";
  assert.deepEqual(roles(news), []);
});

test("split codes can use per-digit labels, never unrelated one-character fields", () => {
  const row = Array.from({ length: 6 }, (_, index) =>
    input({ maxlength: "1", name: "digit-" + index, inputmode: "numeric" }));
  row[0].attrs.autocomplete = "one-time-code";
  assert.deepEqual(roles(form(...row)), [["Code", ...Array(6).fill("Code")]]);
  row[3].attrs.name = "discount";
  assert.deepEqual(roles(form(...row)), []);
});
