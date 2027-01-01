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
  getRootNode() {
    let root = this;
    while (root.parent) root = root.parent;
    return root;
  }
  get ownerDocument() {
    const root = this.getRootNode();
    return root instanceof Document ? root : (root.host?.ownerDocument ?? null);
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
  get title() { return this.heading ?? ""; }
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

test("Dutch sentences and sign-in words name a one-time code", () => {
  const code = { autocomplete: "one-time-code" };
  for (const [attrs, text] of [
    [code, "Voer de code in"], [code, "Vul de 6-cijferige code in uit je authenticator-app"],
    [{ name: "totp" }, "Voer de code in"], [{}, "Code ter verificatie"],
    [{}, "Authenticatiecode"], [{}, "Bevestigingscode"], [{}, "Eenmalige code"],
    [{}, "Inlogcode"], [{ name: "code" }, "Tweestapsverificatie"],
    [{ name: "tfa_form[code]" }, "Code"], [{ type: "tel" }, "SMS-code"],
    [{ type: "number" }, "Code voor tweefactorauthenticatie"],
  ]) {
    const field = input(attrs);
    field.labels.push(label(text));
    assert.deepEqual(roles(form(field)), [["Code", "Code"]], text);
  }
  for (const attrs of [
    { name: "code-de", ...code }, { name: "lang_code_en" }, { name: "Code en", ...code },
    { placeholder: "Vul de kortingscode in", ...code }, { name: "de actiecode" },
    { "aria-label": "Beveiligingscode" }, { "aria-label": "Verificatie" },
  ]) assert.deepEqual(roles(form(input(attrs))), [], JSON.stringify(attrs));
});

test("a field only called code needs its form, a heading or the title to explain it", () => {
  const heading = text => {
    const h = label(text);
    h.tag = "h1";
    return h;
  };
  const field = () => {
    const bare = input({ name: "code", inputmode: "numeric" });
    bare.labels.push(label("Voer de code in"));
    return bare;
  };
  assert.deepEqual(roles(form(field())), []);
  const named = form(field());
  named.attrs.action = "/account/login/two-factor";
  assert.deepEqual(roles(named), [["Code", "Code"]]);
  assert.deepEqual(roles(new Element("main", {}, heading("Tweestapsverificatie"), form(field()))),
    [["Code", "Code"]]);
  assert.deepEqual(roles(new Element("main", {}, heading("Winkelwagen"), form(field()))), []);
  const titled = page(form(field()));
  titled.doc.heading = "Verificatie · Voorbeeld";
  assert.deepEqual(titled.api.scan().forms.map(f => f.purpose), ["Code"]);
  // The words around a field never turn a second field into a code.
  const two = page(form(field(), field()));
  two.doc.heading = "Two-factor authentication";
  assert.deepEqual(two.api.scan().forms, []);
  const login = page(form(username(), password(), field()));
  login.doc.heading = "Two-factor authentication";
  assert.deepEqual(login.api.scan().forms.map(f => f.fields.map(x => x.role)),
    [["Username", "CurrentPassword"]]);
  const promo = page(form(input({ name: "promo code" })));
  promo.doc.heading = "Two-factor authentication";
  assert.deepEqual(promo.api.scan().forms, []);
  const masked = page(form(password({ name: "code" })));
  masked.doc.heading = "Two-factor authentication";
  assert.deepEqual(masked.api.scan().forms.map(f => f.fields.map(x => x.role)), [["Code"]]);
  for (const autocomplete of ["new-password", "current-password"]) {
    const conflict = page(form(password({ name: "code", autocomplete })));
    conflict.doc.heading = "Two-factor authentication";
    assert.deepEqual(conflict.api.scan().forms, []);
  }
  assert.deepEqual(roles(form(password({ autocomplete: "one-time-code" }))), [["Code", "Code"]]);
  masked.doc.heading = "Sign in";
  assert.deepEqual(masked.api.scan().forms.map(f => f.purpose), ["CurrentPassword"]);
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

const allow = () => true;
const values = { Username: "fixture-user", CurrentPassword: "fixture-current" };
function action(...fields) {
  const group = form(...fields);
  const fixture = page(group);
  fixture.doc.active = fields[0];
  const { revision, forms } = fixture.api.scan();
  return { ...fixture, group, target: { revision, ...forms[0] } };
}

test("preparation never authorizes reads or writes", () => {
  const name = username(), pass = password();
  const { api, target } = action(name, pass);
  assert.equal(api.prepare(target), true);
  for (const guard of [undefined, false, () => false, () => 1, () => { throw Error(); }]) {
    assert.equal(api.fill(target, values, guard), "Refused");
    assert.equal(api.capture(target, guard), null);
  }
  for (const change of [
    { revision: target.revision + 1 }, { id: 0 }, { purpose: "Change" }, { fields: [] },
    { fields: target.fields.slice().reverse() }, { fields: [target.fields[1]] },
    { fields: [target.fields[0], target.fields[0]] },
    { fields: [{ ...target.fields[0], role: "NewPassword" }] },
    { fields: [{ ...target.fields[0], max: 1 }] },
  ]) assert.equal(api.prepare({ ...target, ...change }), false);
  assert.equal(name.reads + pass.reads, 0);
  assert.deepEqual([...name.writes, ...pass.writes], []);
});

test("recheck the live focused field, owner, document, visibility and action", () => {
  for (const change of [
    ({ doc }) => doc.focus = false, ({ doc }) => doc.visible = "hidden",
    ({ doc }) => doc.view.document = new Document(),
    ({ doc }) => doc.active = null, ({ doc }) => doc.cover = new Element("div", {}),
    ({ group }) => group.attrs.action = "https://other.invalid",
    (_, pass) => pass.attrs.type = "text", (_, pass) => pass.attrs.readonly = "",
    (_, pass) => pass.attrs.disabled = "", (_, pass) => pass.remove(),
    (_, pass) => pass.attrs.autocomplete = "new-password",
    (_, pass) => pass.attrs.maxlength = "17",
    (fixture, pass) => {
      pass.remove();
      fixture.group.append(password());
      fixture.layout(fixture.doc);
    },
  ]) {
    const pass = password();
    const fixture = action(pass);
    const { api, target } = fixture;
    assert.equal(api.prepare(target), true);
    change(fixture, pass);
    assert.equal(api.prepare(target), false);
    assert.equal(api.fill(target, { CurrentPassword: "fixture" }, allow), "Refused");
    assert.equal(api.capture(target, allow), null);
    assert.deepEqual(pass.writes, []);
    assert.equal(pass.reads, 0);
  }
});

test("isolated setter fills exactly the requested roles without submitting", () => {
  const name = username(), pass = password(), code = input({ autocomplete: "one-time-code" });
  const { api, target } = action(name, pass, code);
  const selected = { ...target, fields: target.fields.slice(0, 2) };
  Object.defineProperty(pass, "value", { set() { assert.fail("page setter"); } });
  assert.equal(api.fill(selected, { ...values, Code: "000000" }, allow), "Refused");
  assert.equal(api.fill(selected, values, allow), "Filled");
  assert.deepEqual(name.writes, [values.Username]);
  assert.deepEqual(pass.writes, [values.CurrentPassword]);
  assert.deepEqual(name.events, ["input", "change"]);
  assert.deepEqual(pass.events, ["input", "change"]);
  assert.deepEqual(code.writes, []);
  assert.equal(code.reads, 0);
  assert.doesNotMatch(JSON.stringify(api.scan()), /fixture/);
});

test("selected field stays bound to its focus even within the same form", () => {
  const name = username(), pass = password();
  const { api, target, doc } = action(name, pass);
  const selected = { ...target, fields: [target.fields[0]] };
  assert.equal(api.fill(selected, { Username: "fixture" }, allow), "Filled");
  doc.active = pass;
  assert.equal(api.fill(selected, { Username: "other" }, allow), "Refused");
  assert.equal(api.fill(target, values, allow), "Refused");
  assert.deepEqual(name.writes, ["fixture"]);
  assert.deepEqual(pass.writes, []);
});

test("stop after each event on changed focus, ownership, replacement or cancellation", () => {
  for (const event of ["input", "change"]) {
    for (const change of [
      ({ doc }) => doc.active = null,
      ({ group }) => group.attrs.action = "//other.invalid/",
      (_, pass) => pass.attrs.type = "text",
      (fixture, pass) => { pass.remove(); fixture.group.append(password()); fixture.layout(fixture.doc); },
      fixture => fixture.allowed = false,
    ]) {
      const name = username(), pass = password();
      const fixture = action(name, pass);
      fixture.allowed = true;
      name.onEvent = e => { if (e.type === event) change(fixture, pass); };
      const result = fixture.api.fill(fixture.target, values, () => fixture.allowed);
      assert.equal(result, "Partial");
      assert.deepEqual(name.events, event === "input" ? ["input"] : ["input", "change"]);
      assert.deepEqual(pass.writes, []);
    }
  }
});

test("reject malformed or overlong values before the first write", () => {
  const name = username(), pass = password({ maxlength: "16" });
  const { api, target } = action(name, pass);
  for (const invalid of ["", "a\0b", "a\nb", "x".repeat(17), 12, null, undefined])
    assert.equal(api.fill(target, { ...values, CurrentPassword: invalid }, allow), "Refused");
  assert.deepEqual(name.writes, []);
  assert.deepEqual(pass.writes, []);
});

test("split codes consume a single complete value in order", () => {
  const digits = Array.from({ length: 6 }, () => input({ autocomplete: "one-time-code", maxlength: "1" }));
  const { api, target } = action(...digits);
  assert.equal(api.prepare({ ...target, fields: target.fields.slice(0, 1) }), false);
  assert.equal(api.fill(target, { Code: "12345" }, allow), "Refused");
  assert.equal(api.fill(target, { Code: "012345" }, allow), "Filled");
  assert.deepEqual(digits.map(d => d.writes), [..."012345"].map(c => [c]));
});

test("capture reads only an explicitly targeted username and intended password", () => {
  const name = username(), old = password({ autocomplete: "current-password" });
  const fresh = password({ autocomplete: "new-password" });
  const again = password({ autocomplete: "new-password" });
  const code = input({ autocomplete: "one-time-code" });
  const { api, target } = action(name, old, fresh, again, code);
  name.typed = "synthetic-user";
  fresh.typed = "synthetic-new";
  assert.equal(api.capture(target, allow), null);
  assert.equal(api.capture({ ...target, fields: target.fields.slice(0, 2) }, allow), null);
  const selected = { ...target, fields: [target.fields[0], target.fields[2]] };
  assert.deepEqual(api.capture(selected, allow), { username: name.typed, password: fresh.typed });
  assert.equal(old.reads + again.reads + code.reads, 0);
  assert.equal(name.reads + fresh.reads, 2);
  assert.doesNotMatch(JSON.stringify(api.scan()), /synthetic/);
});

test("new passwords never enter the current field or diverge from confirmation", () => {
  const old = password({ autocomplete: "current-password" });
  const fresh = password({ autocomplete: "new-password" });
  const again = password({ autocomplete: "new-password" });
  const { api, doc } = action(old, fresh, again);
  doc.active = fresh;
  const { revision, forms: [group] } = api.scan();
  const target = { revision, ...group, fields: group.fields.slice(1) };
  const proposal = { NewPassword: "synthetic-new", Confirmation: "synthetic-new" };
  assert.equal(api.fill(target, { ...proposal, Confirmation: "different" }, allow), "Refused");
  assert.equal(api.fill(target, proposal, allow), "Filled");
  assert.deepEqual(old.writes, []);
  assert.deepEqual(fresh.writes, [proposal.NewPassword]);
  assert.deepEqual(again.writes, [proposal.NewPassword]);
});

test("capture applies the native UTF-8 byte limit before handing off", () => {
  const pass = password();
  const { api, target } = action(pass);
  pass.typed = "🌱".repeat(1025);
  assert.equal(api.capture(target, allow), null);
  pass.typed = "🌱".repeat(1024);
  const captured = api.capture(target, allow);
  assert.equal(captured.username, "");
  assert.equal(captured.password.length, 2048);
});

// Simulate observer batches and monotonic time, including stale queued callbacks.
function clock(doc) {
  let now = 0, number = 0;
  const timers = new Map(), listeners = new Map(), observed = new Set();
  const scans = [];
  let notify;
  Object.assign(doc.view, {
    performance: { now: () => now },
    setTimeout(fn, delay) {
      timers.set(++number, { at: now + delay, fn });
      return number;
    },
    clearTimeout(id) { timers.delete(id); },
    addEventListener(type, fn) { listeners.set(type, fn); },
    removeEventListener(type) { listeners.delete(type); },
    MutationObserver: class {
      constructor(fn) { notify = fn; }
      observe(root) { observed.add(root); }
      disconnect() { observed.clear(); }
    },
  });
  const create = Document.prototype.createTreeWalker;
  class TimedDocument extends Document {
    createTreeWalker(root, mask) {
      if (root === doc) scans.push(now);
      return create.call(this, root, mask);
    }
  }
  const timed = Function("mellowWords", "Document", "Node", "Element", "HTMLInputElement",
    source + "\nreturn mellowForms;")(words, TimedDocument, Node, Element, HTMLInputElement);
  return {
    api: timed(doc), timers, listeners, observed, scans,
    mutate: () => notify(),
    advance(ms) {
      const end = now + ms;
      while (timers.size) {
        const [id, timer] = [...timers.entries()].sort((a, b) => a[1].at - b[1].at)[0];
        if (timer.at > end) break;
        now = timer.at;
        timers.delete(id);
        timer.fn();
      }
      now = end;
    },
  };
}

test("watch is opt-in, detects delayed shadow forms and never reads values", () => {
  const { doc, layout } = page();
  const time = clock(doc);
  const reports = [];
  assert.equal(time.observed.size + time.listeners.size + time.timers.size, 0);
  time.api.watch(report => reports.push(report));
  assert.deepEqual(reports[0].forms, []);
  const host = new Element("x-form", {});
  const pass = password();
  host.shadow = new Root(form(pass));
  host.shadow.host = host;
  doc.append(host);
  layout(doc);
  time.mutate();
  time.advance(100);
  assert.equal(reports[1].forms[0].purpose, "CurrentPassword");
  assert.equal(time.observed.has(host.shadow), true);
  time.listeners.get("focusin")({ isTrusted: false });
  time.advance(300);
  assert.equal(reports.length, 2);
  doc.active = host;
  host.shadow.active = pass;
  time.listeners.get("focusin")({ isTrusted: true });
  time.advance(300);
  assert.ok(reports[2].forms[0].focused);
  pass.attrs.type = "hidden";
  time.mutate();
  time.advance(300);
  assert.deepEqual(reports[3].forms, []);
  assert.equal(pass.reads + pass.writes.length, 0);
  assert.doesNotMatch(JSON.stringify(reports), /synthetic|ticket|fixture/);
});

test("a mutation storm coalesces to four rescans per second with a trailing refresh", () => {
  const field = password();
  const { doc } = page(form(field));
  const time = clock(doc), reports = [];
  time.api.watch(report => reports.push(report));
  for (let i = 0; i < 2500; i++) {
    time.mutate();
    assert.ok(time.timers.size <= 1);
    time.advance(1);
  }
  field.attrs.disabled = "";
  time.mutate();
  time.advance(1100);
  const rescans = time.scans.slice(1);
  assert.ok(rescans.length >= 3);
  for (let i = 4; i < rescans.length; i++) assert.ok(rescans[i] - rescans[i - 4] >= 1000);
  assert.equal(reports.length, 2);
  assert.deepEqual(reports.at(-1).forms, []);
  assert.equal(time.timers.size, 0);
});

test("stop invalidates prepared actions, queued work and observers", () => {
  const pass = password();
  const { doc } = action(pass);
  const time = clock(doc), reports = [];
  time.api.watch(report => reports.push(report));
  const target = { revision: reports[0].revision, ...reports[0].forms[0] };
  assert.equal(time.api.prepare(target), true);
  time.mutate();
  const queued = [...time.timers.values()][0].fn;
  time.api.stop();
  queued();
  time.mutate();
  time.advance(1100);
  assert.equal(time.observed.size + time.listeners.size + time.timers.size, 0);
  assert.equal(reports.length, 1);
  assert.equal(time.api.prepare(target), false);
});

test("automatic reports stop at the per-document budget, even across watch restarts", () => {
  const pass = password();
  const { doc } = page(form(pass));
  const time = clock(doc), reports = [];
  const send = report => reports.push(report);
  time.api.watch(send);
  for (let i = 0; i < 20; i++) {
    doc.active = i % 2 ? null : pass;
    time.mutate();
    time.advance(300);
  }
  time.api.stop();
  assert.equal(reports.length, 8);
  // A new watch still says where the focus is, once, and observes nothing.
  doc.active = pass;
  time.api.watch(send);
  assert.equal(reports.length, 9);
  assert.equal(reports[8].forms[0].focused, reports[8].forms[0].fields[0].id);
  doc.active = null;
  time.mutate();
  time.advance(2000);
  assert.equal(reports.length, 9);
  assert.equal(time.observed.size + time.timers.size, 0);
  assert.equal(pass.reads, 0);
});

test("origin changes veto a stale operation even with an affirmative guard", () => {
  const name = username(), pass = password();
  const { doc, api, target } = action(name, pass);
  const mismatch = { ...target, document: { origin: "https://other.invalid" } };
  assert.equal(api.fill(mismatch, values, allow), "Refused");
  assert.equal(api.capture(mismatch, allow), null);
  doc.url = "https://fixture.invalid:444";
  assert.equal(api.fill(target, values, allow), "Refused");
  assert.equal(api.capture(target, allow), null);
  assert.equal(name.reads + pass.reads + name.writes.length + pass.writes.length, 0);
});

test("masked codes, payment challenges and weak substring matches are not logins", () => {
  for (const attrs of [
    { type: "password", name: "otp" }, { type: "password", name: "verification-code" },
    { type: "password", name: "CardSecurityCode" }, { name: "securityCode" },
    { name: "notPresent" }, { name: "hotProduct" }, { name: "loginSearch" },
    { type: "password", name: "recovery-code" }, { name: "card_cvc", autocomplete: "one-time-code" },
    { name: "securityCode", autocomplete: "cc-csc" },
  ]) assert.deepEqual(roles(form(input(attrs))), [], JSON.stringify(attrs));
});

test("unsupported password rules prevent generation without disclosing their text", () => {
  for (const restrictions of [{ pattern: "" }, { passwordrules: "synthetic-rule" }]) {
    const field = password({ autocomplete: "new-password", ...restrictions });
    const { api, target } = action(field);
    assert.equal(target.fields[0].patterned, true);
    assert.doesNotMatch(JSON.stringify(api.scan()), /synthetic/);
    assert.equal(api.fill(target, { NewPassword: "synthetic" }, allow), "Refused");
    assert.equal(field.writes.length, 0);
  }
  const fresh = password({ autocomplete: "new-password", minlength: "15" });
  const { api, target } = action(fresh);
  assert.equal(api.fill(target, { NewPassword: "short" }, allow), "Refused");
});

test("page names cannot override document or form primitives", () => {
  const field = password();
  const { api, target, doc, group } = action(field);
  for (const key of ["URL", "baseURI", "activeElement", "visibilityState",
    "elementFromPoint", "createTreeWalker", "hasFocus", "host"])
    Object.defineProperty(doc, key, { value: field });
  for (const key of ["getAttribute", "parentElement", "localName", "shadowRoot", "getRootNode"])
    Object.defineProperty(group, key, { value: field });
  assert.equal(api.prepare(target), true);
  group.attrs.action = "//other.invalid";
  assert.equal(api.prepare(target), false);
});

// Save suggestions. settle() lets a form disappear and takes what was offered.
function submission(fields = [username(), password()], owner = form(...fields), ...rest) {
  const button = new Element("button", {});
  button.type = "submit";
  owner.append(button);
  const { doc, layout } = page(owner, ...rest);
  const time = clock(doc);
  const handlers = [], offers = [], state = { allowed: true, guards: 0 };
  Object.assign(doc.view, {
    addEventListener(type, fn, capture) { handlers.push({ type, fn, capture }); },
    removeEventListener(type, fn, capture) {
      const i = handlers.findIndex(h => h.type === type && h.fn === fn && h.capture === capture);
      if (i >= 0) handlers.splice(i, 1);
    },
  });
  const guard = () => { state.guards++; return state.allowed; };
  const send = (type, node, extra = {}) => {
    const event = { type, isTrusted: true, composedPath: () => [node], ...extra };
    for (const h of handlers.filter(h => h.type === type)) h.fn(event);
  };
  const type = (node, text, extra) => {
    node.typed = text;
    send("input", node, { inputType: "insertText", ...extra });
  };
  const [name, pass] = fields;
  const api = time.api;
  api.watchSubmits(offer => offers.push(offer), guard);
  const enter = () => {
    type(name, "synthetic-user");
    type(pass, "synthetic-pass");
  };
  const press = () => { send("click", button); send("submit", owner); };
  const reads = () => fields.reduce((sum, f) => sum + f.reads, 0);
  const settle = (gone = owner) => {
    gone.remove();
    time.advance(2000);
    const offer = offers.at(-1);
    return offer ? { ...offer, ...api.take(offer.id, allow) } : null;
  };
  return { doc, layout, time, handlers, settle, offers, state, guard, send, type, api, name, pass,
    owner, button, enter, press, reads };
}
const login = { username: "synthetic-user", password: "synthetic-pass" };

test("a typed login is offered once after its form disappears, then taken once", () => {
  const f = submission();
  f.enter();
  assert.equal(f.reads() + f.state.guards, 0);
  f.press();
  assert.equal(f.reads(), 2);
  f.time.advance(5000);
  assert.deepEqual(f.offers, []);
  assert.equal(f.api.take(1, allow), null);
  f.owner.remove();
  f.time.advance(2000);
  assert.equal(f.offers.length, 1);
  const [offer] = f.offers;
  assert.deepEqual(Object.keys(offer), ["id", "source", "remaining"]);
  assert.deepEqual(Object.keys(offer.source), ["revision", "id", "purpose", "fields"]);
  assert.equal(offer.source.purpose, "SignIn");
  assert.deepEqual(offer.source.fields.map(x => x.role), ["Username", "CurrentPassword"]);
  assert.ok(offer.source.revision > 0 && offer.remaining > 0 && offer.remaining < 120000);
  assert.doesNotMatch(JSON.stringify(offer), /synthetic|fixture/);
  assert.equal(f.api.take(offer.id + 1, allow), null);
  assert.deepEqual(f.api.take(offer.id, allow), login);
  assert.equal(f.api.take(offer.id, allow), null);
  assert.equal(f.reads(), 2);
  assert.equal(f.time.timers.size, 0);
});

test("without an explicit watch nothing listens, and a guard refusal reads nothing", () => {
  const f = submission();
  f.api.stop();
  assert.equal(f.handlers.length, 0);
  f.enter();
  f.press();
  f.api.watchSubmits(() => assert.fail("offer"));
  assert.equal(f.handlers.length, 0);
  for (const allowed of [false, 1, undefined]) {
    const g = submission();
    g.state.allowed = allowed;
    g.enter();
    g.press();
    assert.equal(g.state.guards, 1);
    assert.equal(g.reads() + g.time.timers.size, 0);
  }
  assert.equal(f.reads() + f.time.timers.size, 0);
});

test("script submissions and unrelated gestures never read a value", () => {
  for (const act of [
    f => f.send("submit", f.owner),
    f => { f.send("click", f.button, { isTrusted: false }); f.send("submit", f.owner); },
    f => { f.send("click", f.button); f.send("submit", f.owner, { isTrusted: false }); },
    f => { f.send("click", f.owner); f.send("submit", f.owner); },
    f => { f.button.type = "button"; f.press(); },
    f => { f.send("click", f.button); f.time.advance(1000); f.send("submit", f.owner); },
    f => { f.send("click", f.button); f.send("submit", form()); f.send("submit", f.owner); },
    f => { f.send("keydown", f.pass, { key: "a" }); f.send("submit", f.owner); },
    f => { f.send("keydown", f.pass, { key: "Enter", isComposing: true }); f.send("submit", f.owner); },
    f => { f.send("keydown", f.pass, { key: "Enter", repeat: true }); f.send("submit", f.owner); },
    f => { f.doc.focus = false; f.press(); },
    f => { f.doc.url = "https://other.invalid"; f.press(); },
    f => { f.owner.attrs.action = "https://other.invalid"; f.press(); },
    f => { f.button.attrs.formaction = "//other.invalid"; f.press(); },
  ]) {
    const f = submission();
    f.enter();
    act(f);
    assert.equal(f.reads(), 0, act.toString());
    assert.equal(f.time.timers.size, 0);
  }
});

test("Enter in a field and a click on an icon inside the button both count", () => {
  for (const act of [
    f => f.send("keydown", f.pass, { key: "Enter" }),
    f => f.send("click", null, { composedPath: () => [new Element("svg", {}), f.button, f.owner] }),
  ]) {
    const f = submission();
    f.enter();
    act(f);
    f.send("submit", f.owner);
    assert.deepEqual(f.settle()?.password, login.password);
  }
});

test("only passwords typed since the watch began qualify", () => {
  for (const act of [
    () => {},
    f => f.type(f.name, "synthetic-user"),
    f => f.type(f.pass, "synthetic-pass", { isTrusted: false }),
    f => f.type(f.pass, "synthetic-pass", { inputType: "insertReplacementText" }),
    f => { f.enter(); f.type(f.pass, "synthetic-pass", { inputType: "insertReplacementText" }); },
    f => { f.enter(); f.send("input", f.pass, { isTrusted: false }); },
    f => { f.enter(); f.api.watchSubmits(() => {}, f.guard); },
    f => {
      f.enter();
      f.doc.active = f.name;
      const { revision, forms: [group] } = f.api.scan();
      assert.equal(f.api.fill({ revision, ...group }, values, allow), "Filled");
      f.name.reads = f.pass.reads = 0;
    },
  ]) {
    const f = submission();
    act(f);
    f.press();
    assert.equal(f.reads(), 0, act.toString());
    assert.equal(f.settle(), null);
  }
  const f = submission();
  f.doc.active = f.name;
  const { revision, forms: [group] } = f.api.scan();
  f.api.fill({ revision, ...group }, values, allow);
  f.type(f.pass, "synthetic-pass", { inputType: "insertFromPaste" });
  f.press();
  assert.deepEqual(f.settle().username, values.Username);
});

test("new passwords are intended, other secrets and incomplete logins stay unread", () => {
  const old = password({ autocomplete: "current-password" });
  const fresh = password({ autocomplete: "new-password" });
  const again = password({ autocomplete: "new-password" });
  const code = input({ autocomplete: "one-time-code" });
  const f = submission([username(), fresh, old, again, code]);
  f.enter();
  f.press();
  assert.equal(old.reads + again.reads + code.reads, 0);
  const held = f.settle();
  assert.equal(held.source.purpose, "Change");
  assert.deepEqual(held.source.fields.map(x => x.role), ["Username", "NewPassword"]);
  assert.equal(held.password, login.password);

  for (const fields of [[password()], [input({ autocomplete: "one-time-code" })],
    [username()], [password(), username()], [username(), password({ name: "cvv" })]]) {
    const g = submission(fields);
    for (const field of fields) g.type(field, "synthetic");
    g.press();
    assert.equal(g.reads() + g.time.timers.size, 0);
  }
  for (const text of ["", "a\nb", "x".repeat(4097)]) {
    const g = submission();
    g.enter();
    g.type(g.name, text);
    g.press();
    assert.equal(g.settle(), null);
  }
});

test("a submit inside an open shadow root is found on that root", () => {
  const host = new Element("x-form", {});
  const name = username(), pass = password(), owner = form(name, pass);
  host.shadow = new Root(owner);
  host.shadow.host = host;
  const f = submission([username(), password()], form(), host);
  const button = new Element("button", {});
  button.type = "submit";
  owner.append(button);
  f.layout(f.doc);
  const inner = [];
  host.shadow.addEventListener = (type, fn) => inner.push(fn);
  host.shadow.removeEventListener = (type, fn) => inner.splice(inner.indexOf(fn), 1);
  f.type(name, login.username);
  f.type(pass, login.password);
  f.send("click", button);
  f.send("click", button);
  assert.equal(inner.length, 1);
  inner[0]({ isTrusted: true, composedPath: () => [owner] });
  assert.equal(f.settle(host).password, login.password);
  f.api.stop();
  assert.equal(inner.length, 0);
});

test("failure or ambiguity after submission discards the login", () => {
  for (const act of [
    // A form that returns behind a spinner, as new nodes or with a correction.
    f => {
      f.owner.remove();
      f.time.advance(600);
      const retry = form(username(), password());
      f.doc.append(retry);
      f.layout(f.doc);
      f.time.advance(2000);
      retry.remove();
    },
    f => { f.type(f.pass, "synthetic-other"); f.owner.remove(); },
    f => { f.send("click", new Element("a", {})); f.owner.remove(); },
    f => { f.time.advance(30000); f.owner.remove(); },
    f => { f.doc.visible = "hidden"; f.owner.remove(); },
    f => { f.doc.url = "https://other.invalid"; f.owner.remove(); },
    f => { f.state.allowed = false; f.owner.remove(); },
    f => { f.api.drop(1); f.owner.remove(); },
    f => { f.send("pagehide", f.doc); f.owner.remove(); },
    f => { f.api.stop(); f.owner.remove(); },
  ]) {
    const f = submission();
    f.enter();
    f.press();
    act(f);
    f.time.advance(3000);
    assert.deepEqual(f.offers, [], act.toString());
    assert.equal(f.api.take(1, allow), null, act.toString());
    assert.equal(f.time.timers.size, 0, act.toString());
  }
});

test("covered forms and short spinners do not count as gone", () => {
  const f = submission();
  f.enter();
  f.press();
  f.doc.cover = new Element("div", {});
  f.time.advance(3000);
  f.pass.style.visibility = "hidden";
  f.time.advance(600);
  f.pass.style.visibility = "visible";
  f.time.advance(600);
  f.pass.style.visibility = "hidden";
  f.time.advance(600);
  assert.deepEqual(f.offers, []);
  f.time.advance(1000);
  assert.equal(f.offers.length, 1);
});

test("an unanswered offer expires and a refused take consumes it", () => {
  for (const end of [
    f => f.time.advance(120000),
    (f, id) => assert.equal(f.api.take(id, () => false), null),
    (f, id) => assert.equal(f.api.take(id), null),
    (f, id) => assert.equal(f.api.take(id, () => { throw Error(); }), null),
    (f, id) => assert.equal(f.api.take(id, () => {
      assert.equal(f.api.take(id, allow), null);
      return false;
    }), null),
    (f, id) => f.api.drop(id),
    f => f.api.stop(),
    f => f.send("pagehide", f.doc),
  ]) {
    const f = submission();
    f.enter();
    f.press();
    f.owner.remove();
    f.time.advance(2000);
    const [{ id }] = f.offers;
    end(f, id);
    assert.equal(f.api.take(id, allow), null);
    assert.equal(f.time.timers.size, 0);
  }
});

test("a resubmission replaces the login, and identifiers are never reused", () => {
  const f = submission();
  f.enter();
  f.press();
  f.type(f.pass, "synthetic-second");
  f.press();
  f.owner.remove();
  f.time.advance(2000);
  assert.deepEqual(f.offers.map(o => o.id), [2]);
  assert.equal(f.api.take(1, allow), null);
  assert.equal(f.api.take(2, allow).password, "synthetic-second");
});

test("submissions stay independent of form reports", () => {
  const f = submission();
  f.enter();
  f.press();
  f.doc.url = "https://fixture.invalid/welcome";
  f.owner.remove();
  const reports = [];
  f.api.watch(report => reports.push(report));
  f.time.advance(2000);
  assert.equal(f.offers.length, 1);
  assert.doesNotMatch(JSON.stringify([reports, f.api.scan()]), /synthetic/);
  f.api.stop();
  assert.equal(f.handlers.length + f.time.timers.size, 0);
});

test("the button follows the focused field without forwarding its value or consuming form revisions", () => {
  const pass = password();
  const { doc } = action(pass);
  const time = clock(doc), reports = [], boxes = [];
  time.api.watch(r => reports.push(r), b => boxes.push(b));
  const { revision, forms: [group] } = reports[0];
  assert.deepEqual(boxes, [{ revision, field: group.focused, x: 10, y: 10,
    width: 120, height: 24, view_width: 1000, view_height: 700 }]);
  for (let i = 0; i < 10; i++) {
    pass.rect.top += 1;
    time.listeners.get("scroll")();
    time.advance(300);
  }
  assert.equal(boxes.length, 11);
  assert.equal(reports.length, 1);
  assert.equal(boxes.at(-1).y, 20);
  doc.active = null;
  time.listeners.get("focusout")();
  time.advance(300);
  assert.equal(reports.at(-1).forms[0].focused, null);
  assert.equal(boxes.length, 11);
  time.api.stop();
  assert.equal(pass.reads, 0);
});

test("the field button follows focus after mutation observation has stopped", () => {
  const pass = password(), { doc } = action(pass);
  const time = clock(doc), reports = [], boxes = [];
  const watch = () => time.api.watch(r => reports.push(r), b => boxes.push(b));
  watch();
  for (let i = 0; i < 10; i++) {
    doc.active = i % 2 ? pass : null;
    time.listeners.get(i % 2 ? "focusin" : "focusout")();
    time.advance(300);
  }
  assert.equal(time.observed.size, 0);
  assert.equal(reports.length, 11);
  watch();
  pass.rect.top = 60;
  time.listeners.get("scroll")();
  time.advance(300);
  assert.equal(boxes.at(-1).y, 60);
  assert.equal(time.observed.size, 0);
  time.api.stop();
  assert.equal(pass.reads + time.listeners.size + time.timers.size, 0);
});
