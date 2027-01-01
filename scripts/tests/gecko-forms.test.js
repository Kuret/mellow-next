"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const source = name => fs.readFileSync(
  path.resolve(__dirname, "../../helpers/gecko", name), "utf8",
);
const host = source("host.js");
const reader = host.slice(host.indexOf("function listenForCommands("),
  host.indexOf("// Wait for both the extension"));
const watch = { Watch: { generation: 1, forms: true, submits: false } };
const field = { id: 2, role: "Username", min: null, max: null, patterned: false };
const origin = "https://login.example.test";
const doc = { generation: 1, top: 41, frame: 41, frame_id: 0, origin, top_origin: origin };
const target = { document: doc, revision: 1, id: 3, purpose: "Username", fields: [field] };
const prepare = { Prepare: { ticket: 1, target } };
const fill = { Fill: { ticket: 1, target, lengths: [["Username", 4]] } };

function packet(id, meta, body = "") {
  const bytes = Buffer.from(JSON.stringify(meta));
  const header = Buffer.alloc(12);
  header.write("MLF1");
  header.writeUInt32LE(id, 4);
  header.writeUInt32LE(bytes.length, 8);
  return Buffer.concat([header, bytes, Buffer.from(body)]);
}

function connection(manager, receive) {
  const socket = {};
  vm.runInNewContext(source("forms.js") + "\n" + reader + "\nlistenForCommands(receive)", {
    socket, manager, receive, closed: false, deferred: [],
    encode: new TextEncoder(), decode: new TextDecoder("utf-8", { fatal: true }),
    quit(error) { throw error; },
  });
  return bytes => socket.ondata({ data: Uint8Array.from(bytes).buffer });
}

test("MLF1 preserves profile routing, byte boundaries and ordinary commands", () => {
  for (const id of [0, 7]) {
    const seen = [];
    let owned;
    const write = connection(!!id, message => {
      if (id) assert.equal(message.Send.id, id);
      const command = id ? message.Send.command : message;
      if (!command.privateForms) return seen.push(command);
      command.privateForms((meta, bytes) => {
        if (meta.Fill) {
          owned = bytes;
          assert.equal(new TextDecoder().decode(bytes), "éML");
        }
        seen.push(structuredClone(meta));
      });
    });
    const close = id ? { Send: { id, command: "Close" } } : "Close";
    const bytes = Buffer.concat([packet(id, watch), packet(id, fill, "éML"),
      Buffer.from(JSON.stringify(close) + "\n")]);
    for (const byte of bytes) write([byte]);
    assert.deepEqual(seen, [watch, fill, "Close"]);
    assert.ok(owned.every(byte => byte === 0));
  }
});

test("bad lengths, wrong routes and malformed headers fail without echoing input", () => {
  for (const bytes of [
    packet(9, watch), packet(0, { Fill: { ...fill.Fill, lengths: [["Code", 4]] } }),
    packet(0, { Fill: { ...fill.Fill, lengths: [["Username", 4097]] } }),
    packet(0, { Watch: { ...watch.Watch, generation: 0 } }),
    packet(0, { Watch: watch.Watch, Fill: fill.Fill }),
    packet(0, { junk: "canary" }), packet(0, { junk: "x".repeat(32768) }),
  ]) {
    let calls = 0;
    assert.throws(() => connection(false, () => calls++)(bytes), /^Error: Invalid form transfer\.$/);
    assert.equal(calls, 0);
  }
});

test("a policy or startup queue cannot retain a fill body", () => {
  let deferred;
  connection(false, command => { deferred = command; })(packet(0, fill, "test"));
  deferred.privateForms((_, bytes) => assert.equal(bytes, null));
});

function childFixture() {
  let now = 100;
  const calls = [];
  const Actor = vm.runInNewContext(
    source("MellowChild.sys.mjs").replaceAll("export ", "") + "\nMellowChild",
    {
      JSWindowActorChild: class {},
      ChromeUtils: { now: () => now },
      TextDecoder,
      createFormScanner: () => ({
        watch() {}, stop() {}, prepare: () => true,
        fill(_, values, guard) {
          if (!guard()) return "Refused";
          calls.push(values.Username.length);
          return guard() ? "Filled" : "Partial";
        },
      }),
    },
  );
  const actor = new Actor();
  const document = { hasFocus: () => true, nodePrincipal: { isContentPrincipal: true, originNoSuffix: origin } };
  actor.document = document;
  actor.contentWindow = {
    document, isSecureContext: true, performance: { now: () => now },
    navigation: { addEventListener() {}, removeEventListener() {} },
  };
  actor.browsingContext = { parent: null, docShell: { isNavigating: false } };
  actor.manager = { isCurrentGlobal: true, innerWindowId: doc.top };
  const send = (name, data) => actor.receiveMessage({ name, data: { epoch: 1, ...data } });
  send("FormWatch", { document: doc });
  const put = (bytes = new TextEncoder().encode("test")) =>
    send("FormFill", { ...fill.Fill, bytes });
  return { actor, calls, send, put, expire() { now += 60000; } };
}

test("only the prepared child can consume a fill, once", () => {
  const { calls, send, put } = childFixture();
  assert.equal(put(), "Refused");
  assert.equal(send("FormPrepare", prepare.Prepare), true);
  const bytes = new TextEncoder().encode("test");
  assert.equal(put(bytes), "Filled");
  assert.ok(bytes.every(b => b === 0));
  assert.equal(put(), "Refused");
  assert.deepEqual(calls, [4]);
});

test("stale actors, replacement documents and non-top contexts lose their choice", () => {
  for (const change of [
    ({ actor }) => { actor.manager.isCurrentGlobal = false; },
    ({ actor }) => { actor.manager.innerWindowId++; },
    ({ actor }) => { actor.browsingContext.parent = {}; },
    ({ actor }) => { actor.document = { ...actor.document }; },
    ({ actor }) => { actor.contentWindow.isSecureContext = false; },
    ({ actor }) => { actor.document.nodePrincipal.originNoSuffix = "https://other.test"; },
    ({ actor }) => { actor.browsingContext.docShell.isNavigating = true; },
    ({ actor }) => { actor.document.hasFocus = () => false; },
    ({ actor }) => actor.didDestroy(),
    ({ send }) => send("FormDrop", { ticket: 1 }),
    ({ send }) => send("FormStop"),
    ({ expire }) => expire(),
  ]) {
    const fixture = childFixture();
    assert.equal(fixture.send("FormPrepare", prepare.Prepare), true);
    change(fixture);
    const bytes = new TextEncoder().encode("test");
    assert.equal(fixture.put(bytes), "Refused");
    assert.ok(bytes.every(b => b === 0));
    assert.deepEqual(fixture.calls, []);
  }
});

test("undecodable and null-containing private data are discarded", () => {
  for (const bytes of [Uint8Array.of(255, 1, 2, 3), Uint8Array.of(97, 0, 98, 99)]) {
    const { send, put, calls } = childFixture();
    assert.equal(send("FormPrepare", prepare.Prepare), true);
    assert.equal(put(bytes), "Refused");
    assert.ok(bytes.every(b => b === 0));
    assert.deepEqual(calls, []);
  }
});

test("the parent ignores old managers, subframes and forged actor replies", () => {
  const events = [];
  const { MellowParent, listenToForms } = vm.runInNewContext(
    source("MellowParent.sys.mjs").replaceAll("export ", "") +
      "\n({ MellowParent, listenToForms })",
    { JSWindowActorParent: class {} },
  );
  const actor = new MellowParent();
  const host = {};
  const root = { embedderElement: host };
  root.top = root;
  listenToForms(host, (_, report) => events.push(report));
  actor.manager = { isCurrentGlobal: true };
  actor.browsingContext = root;
  const report = { name: "FormReport", data: 1 };
  actor.receiveMessage(report);
  root.currentWindowGlobal = actor.manager;
  actor.browsingContext = { top: root, parent: root };
  actor.receiveMessage(report);
  actor.browsingContext = root;
  actor.receiveMessage({ name: "Filled", data: 2 });
  actor.receiveMessage(report);
  actor.manager.isCurrentGlobal = false;
  actor.receiveMessage(report);
  assert.deepEqual(events, [1]);
});

function parentFixture() {
  let receiver, now = 0, release;
  const events = [], messages = [];
  const actor = {
    sendAsyncMessage(name) { messages.push(name); },
    sendQuery(name) {
      messages.push(name);
      return new Promise(resolve => { release = resolve; });
    },
  };
  const page = {
    innerWindowId: doc.top, isCurrentGlobal: true, isActiveInTab: true,
    documentPrincipal: { isContentPrincipal: true, originNoSuffix: origin },
    documentURI: { spec: origin + "/" }, getActor: () => actor,
  };
  const browser = {
    currentURI: page.documentURI, browsingContext: { currentWindowGlobal: page },
    securityUI: { isSecureContext: true, state: 1, secInfo: { serverCert: {}, errorCode: 0 } },
  };
  const forms = vm.runInNewContext(source("forms.js") + "\nmakeForms(() => true, () => browser.loading)", {
    browser, URL, web: () => true, encode: new TextEncoder(),
    listenToForms(_, listener) { receiver = listener; },
    ChromeUtils: { now: () => now },
    Ci: { nsIWebProgressListener: { STATE_IS_SECURE: 1, STATE_CERT_USER_OVERRIDDEN: 2 } },
    transmit(bytes) {
      const buffer = Buffer.from(bytes);
      assert.equal(buffer.toString("ascii", 0, 4), "MLF1");
      assert.equal(buffer.readUInt32LE(4), buffer.length - 8);
      events.push(JSON.parse(buffer.subarray(8)));
    },
  });
  const report = (epoch = 1, source = page) => receiver(source, {
    epoch,
    report: { revision: 1, overflow: false, forms: [{
      id: target.id, purpose: target.purpose, focused: field.id,
      fields: [{ ...field, value: "ignored" }], title: "ignored",
    }] },
  });
  forms.focus(true);
  return { forms, browser, page, events, messages, report,
    release: value => release(value), expire() { now = 60000; } };
}

test("only native HTTPS identity and an active pane permit a watch", () => {
  for (const change of [
    ({ forms }) => forms.focus(false),
    ({ forms }) => forms.inspect(),
    ({ page }) => { page.isActiveInTab = false; },
    ({ page }) => { page.documentPrincipal.isContentPrincipal = false; },
    ({ page }) => { page.documentPrincipal.originNoSuffix = "https://other.test"; },
    ({ browser }) => { browser.securityUI.state |= 2; },
    ({ browser }) => { browser.securityUI.secInfo.errorCode = 1; },
    ({ browser }) => { browser.currentURI = { spec: origin + "/replacement" }; },
  ]) {
    const fixture = parentFixture();
    change(fixture);
    fixture.forms.receive(watch);
    assert.deepEqual(fixture.messages, []);
    assert.deepEqual(fixture.events, [{ Capabilities: {
      fill: false, capture: false, submits: false, frames: false,
    } }]);
  }
});

test("only current reports and query replies can authorize one dispatch", async () => {
  const { forms, report, release, messages, events, page } = parentFixture();
  forms.receive(watch);
  report(2);
  report(1, { ...page });
  assert.equal(events.length, 1);
  report();
  assert.equal(events.length, 2);
  assert.deepEqual(events[1].Forms.document, doc);
  assert.deepEqual(events[1].Forms.forms[0].fields, [field]);
  assert.ok(!JSON.stringify(events).includes("ignored"));
  const ready = forms.receive(prepare);
  release(true);
  await ready;
  assert.deepEqual(events.at(-1), { Prepared: prepare.Prepare });
  const done = forms.receive(fill, new Uint8Array(4));
  release("Filled");
  await done;
  assert.deepEqual(events.at(-1), { Filled: { ticket: 1, roles: ["Username"] } });
  await forms.receive(fill, new Uint8Array(4));
  await forms.receive(prepare);
  for (const name of ["Take", "Capture", "InspectUsername"]) {
    forms.receive({ [name]: { ticket: 2, target } });
    assert.equal(events.at(-1).Refused.reason, "Unsupported");
  }
  assert.deepEqual(messages, ["FormWatch", "FormPrepare", "FormFill"]);
});

test("navigation, revocation and expiry during preparation prevent delivery", async () => {
  for (const change of [
    ({ forms }) => forms.stop(),
    ({ forms }) => forms.focus(false),
    ({ forms }) => forms.receive({ Drop: { ticket: 1 } }),
    ({ forms }) => forms.receive(watch),
    ({ browser, page }) => { browser.browsingContext.currentWindowGlobal = { ...page }; },
    ({ expire }) => expire(),
  ]) {
    const fixture = parentFixture();
    const { forms, report, release, events, messages } = fixture;
    forms.receive(watch);
    report();
    const ready = forms.receive(prepare);
    change(fixture);
    release(true);
    await ready;
    await forms.receive(fill, new Uint8Array(4));
    assert.ok(!events.some(event => event.Prepared));
    assert.ok(!messages.includes("FormFill"));
  }
});

test("only observation can wait for the committed document to finish loading", () => {
  for (const replace of [false, true]) {
    const { forms, messages, browser, page } = parentFixture();
    browser.loading = true;
    forms.receive(watch);
    assert.deepEqual(messages, []);
    if (replace) browser.browsingContext.currentWindowGlobal = { ...page };
    browser.loading = false;
    forms.settled();
    assert.deepEqual(messages, replace ? [] : ["FormWatch"]);
  }
});

test("a trusted blur interrupts an in-progress write even if focus immediately returns", () => {
  const { actor, send, put } = childFixture();
  assert.equal(send("FormPrepare", prepare.Prepare), true);
  actor.scanner.fill = (_, values, guard) => {
    assert.equal(guard(), true);
    actor.handleEvent({ type: "blur", isTrusted: true });
    assert.equal(guard(), false);
    return "Partial";
  };
  assert.equal(put(), "Partial");
  assert.equal(put(), "Refused");
});

function control(attrs = {}, localName = "input") {
  return {
    localName, type: localName === "input" ? "text" : "textarea",
    selectionStart: 0, selectionEnd: 4, value: "test", ...attrs,
    getAttribute: name => attrs[name] ?? null,
  };
}

function selectionFixture(active) {
  const { actor } = childFixture();
  const sent = [], records = [], watched = new Map();
  let notify, disconnected = false;
  actor.contentWindow.MutationObserver = class {
    constructor(callback) { notify = callback; }
    observe(node, options) { watched.set(node, options); }
    takeRecords() { return records.splice(0); }
    disconnect() { disconnected = true; }
  };
  actor.contentWindow.getSelection = () => "page text";
  actor.sendAsyncMessage = (name, data) => { if (name === "Selection") sent.push(data); };
  actor.document.activeElement = active;
  return {
    actor, sent, records, watched, disconnected: () => disconnected,
    event: type => actor.handleEvent({ type, isTrusted: true, composedTarget: actor.document.activeElement }),
    flush: () => notify(records.splice(0)),
  };
}

test("typed passwords stay private after the page reveals them", () => {
  const seen = control({ type: "password" });
  const typed = selectionFixture(seen);
  typed.event("input");
  seen.type = "text";
  typed.event("select");
  typed.event("selectionchange");
  assert.deepEqual(typed.sent, ["", "", ""]);

  // Revealed before this actor saw any event for the field.
  const early = selectionFixture(control({ hasBeenTypePassword: true }));
  early.event("select");
  assert.deepEqual(early.sent, [""]);
});

test("a password field that is swapped for a text field stays private", () => {
  for (const flush of [false, true]) {
    const parent = {}, old = control({ type: "password", name: "old", parentNode: parent });
    const f = selectionFixture(old);
    f.event("input");
    assert.equal(f.watched.get(parent).childList, true);
    const next = control({ name: "new", parentNode: parent });
    const other = control({ name: "user", value: "name", parentNode: parent });
    f.actor.document.activeElement = next;
    f.records.push(
      { type: "childList", target: parent, addedNodes: [next, other], removedNodes: [] },
      { type: "childList", target: parent, addedNodes: [], removedNodes: [old] },
    );
    if (flush) f.flush();
    f.event("select");
    assert.ok(f.sent.every(text => text === ""));
    f.actor.document.activeElement = other;
    f.event("select");
    assert.equal(f.sent.at(-1), "name");
  }
});

test("hand-typed codes and sensitive autocomplete fields send no selection", () => {
  for (const attrs of [
    { autocomplete: "one-time-code" }, { autocomplete: "section-a ONE-TIME-CODE webauthn" },
    { autocomplete: "current-password" }, { autocomplete: "new-password" },
    { autocomplete: "cc-csc" }, { name: "otp" }, { id: "totpCode" }, { name: "otp-1" },
    { placeholder: "Verification code" }, { "aria-label": "One-time passcode" },
    { name: "user[mfa_code]" },
  ]) {
    const f = selectionFixture(control(attrs));
    f.event("select");
    assert.deepEqual(f.sent, [""], JSON.stringify(attrs));
  }
  const area = selectionFixture(control({ autocomplete: "one-time-code" }, "textarea"));
  area.event("select");
  assert.deepEqual(area.sent, [""]);
});

test("shadow fields use the same protection and ordinary text remains selectable", () => {
  for (const root of ["shadowRoot", "openOrClosedShadowRoot"]) {
    const f = selectionFixture({ localName: "x-field", [root]: {
      activeElement: control({ hasBeenTypePassword: true }),
    } });
    f.event("select");
    f.actor.document.activeElement[root].activeElement = control();
    f.event("select");
    assert.deepEqual(f.sent, ["", "test"]);
  }
  for (const attrs of [
    {}, { autocomplete: "username" }, { autocomplete: "off", name: "promo_code" },
    { name: "photoshop" }, { placeholder: "Search" },
  ]) {
    const f = selectionFixture(control(attrs));
    f.event("select");
    assert.deepEqual(f.sent, ["test"], JSON.stringify(attrs));
  }
  const area = selectionFixture(control({ placeholder: "Verification code notes" }, "textarea"));
  area.event("select");
  assert.deepEqual(area.sent, ["test"]);
  const page = selectionFixture({ localName: "body" });
  page.event("selectionchange");
  assert.deepEqual(page.sent, ["page text"]);
});

test("an earlier selection is cleared once its field becomes private", () => {
  const field = control(), f = selectionFixture(field);
  f.event("select");
  f.records.push({ type: "attributes", target: field, attributeName: "placeholder" });
  f.flush();
  assert.deepEqual(f.sent, ["test"]);
  field.type = "password";
  f.records.push({ type: "attributes", target: field, attributeName: "type" });
  f.flush();
  assert.deepEqual(f.sent, ["test", ""]);
  // Focus moving from text to a private field replaces the old selection too.
  f.actor.document.activeElement = control();
  f.event("select");
  f.actor.document.activeElement = control({ name: "otp" });
  f.event("focusin");
  assert.deepEqual(f.sent.slice(2), ["test", ""]);
  // An unfocused document must not clear the focused frame's selection.
  f.actor.document.hasFocus = () => false;
  f.flush();
  assert.equal(f.sent.length, 4);
  f.actor.didDestroy();
  assert.equal(f.disconnected(), true);
});

test("a filled text field cannot send its value through ordinary selection events", () => {
  const { actor, send, put } = childFixture();
  actor.document.activeElement = control();
  assert.equal(actor.selection(), "test");
  assert.equal(send("FormPrepare", prepare.Prepare), true);
  assert.equal(put(), "Filled");
  send("FormStop");
  assert.equal(actor.selection(), "");
});

test("one socket read separates ordinary controls from opaque private bytes", () => {
  const events = [];
  const write = connection(false, command => {
    if (command.privateForms) {
      command.privateForms((header, bytes) =>
        events.push([Object.keys(header)[0], bytes.length]));
    } else events.push(structuredClone(command));
  });
  const control = Buffer.from('{"Web":{"Focus":true}}\n');
  const bytes = Buffer.concat([
    control, packet(0, watch), packet(0, prepare),
    packet(0, fill, "\n{}\n"), Buffer.from('"Close"\n'),
  ]);
  write(bytes);
  assert.deepEqual(events, [
    { Web: { Focus: true } }, ["Watch", 0], ["Prepare", 0], ["Fill", 4], "Close",
  ]);
});
