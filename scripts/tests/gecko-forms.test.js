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

function childFixture(request = { forms: true, submits: false }) {
  let now = 100;
  const shared = { dropped: [], login: null };
  const calls = [];
  const Actor = vm.runInNewContext(
    source("MellowChild.sys.mjs").replaceAll("export ", "") + "\nMellowChild",
    {
      JSWindowActorChild: class {},
      ChromeUtils: { now: () => now },
      TextDecoder, TextEncoder,
      createFormScanner: () => ({
        watch(report, box) {
          shared.watches = (shared.watches ?? 0) + 1;
          Object.assign(shared, { report, box });
        },
        stop() { shared.offer = null; }, prepare: () => true,
        fill(_, values, guard) {
          if (!guard()) return "Refused";
          calls.push(values.Username.length);
          return guard() ? "Filled" : "Partial";
        },
        watchSubmits(offer, guard) { Object.assign(shared, { offer, guard }); },
        take(id, guard) {
          const login = shared.login;
          shared.login = null;
          return id === 7 && guard() === true ? login : null;
        },
        drop(id) { shared.dropped.push(id); },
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
  send("FormWatch", { document: doc, ...request });
  const put = (bytes = new TextEncoder().encode("test")) =>
    send("FormFill", { ...fill.Fill, bytes });
  return { actor, calls, send, put, shared, expire() { now += 60000; } };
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
  listenToForms(host, (_, report, name) => events.push([name, report]));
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
  actor.manager.isCurrentGlobal = true;
  for (const name of ["FormField", "FormOffer", "FormLogin"])
    actor.receiveMessage({ name, data: 1 });
  assert.deepEqual(events,
    [["FormReport", 1], ["FormField", 1], ["FormOffer", 1], ["FormLogin", 1]]);
});

function parentFixture() {
  let receiver, now = 0, release, timer;
  const events = [], messages = [], sent = [], bodies = [], packets = [];
  const actor = {
    sendAsyncMessage(name, data) { messages.push(name); sent.push(structuredClone(data)); },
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
    setTimeout(call, delay) { return (timer = { call, delay }); },
    clearTimeout(old) { if (timer === old) timer = null; },
    Ci: { nsIWebProgressListener: { STATE_IS_SECURE: 1, STATE_CERT_USER_OVERRIDDEN: 2 } },
    transmit(bytes) {
      packets.push(new Uint8Array(bytes));
      const buffer = Buffer.from(bytes.slice(0));
      assert.equal(buffer.toString("ascii", 0, 4), "MLF1");
      const end = 8 + buffer.readUInt32LE(4);
      const event = JSON.parse(buffer.subarray(8, end));
      const size = event.Values?.lengths.reduce((sum, [, n]) => sum + n, 0) ?? 0;
      assert.equal(buffer.length, end + size);
      if (size) bodies.push(buffer.toString("utf8", end));
      events.push(event);
    },
  });
  const report = (epoch = 1, source = page) => receiver(source, {
    epoch,
    report: { revision: 1, overflow: false, forms: [{
      id: target.id, purpose: target.purpose, focused: field.id,
      fields: [{ ...field, value: "ignored" }], title: "ignored",
    }] },
  }, "FormReport");
  forms.focus(true);
  const child = (name, data, epoch = 1, source = page) => receiver(source, { epoch, ...data }, name);
  return { forms, browser, page, events, messages, report, sent, bodies, packets, child,
    advance(ms) { now += ms; }, timer: () => timer,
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

const password = { ...field, id: 4, role: "CurrentPassword" };
const submits = { Watch: { generation: 1, forms: false, submits: true } };
const login = { revision: 1, id: 3, purpose: "SignIn", fields: [field, password] };
const proposal = { id: 7, source: login, remaining: 120000 };
const userCanary = "typed-user-canary", secretCanary = "typed-sécret-canary";

function typedLogin() {
  const parts = [userCanary, secretCanary].map(text => new TextEncoder().encode(text));
  return {
    lengths: [["Username", parts[0].length], ["CurrentPassword", parts[1].length]],
    bytes: Uint8Array.from(Buffer.concat(parts)),
  };
}

function offered() {
  const fixture = parentFixture();
  fixture.forms.receive(submits);
  fixture.child("FormOffer", proposal);
  return fixture;
}

test("nothing observes submissions unless they were asked for", () => {
  const { shared } = childFixture();
  assert.equal(shared.offer, undefined);
  const fixture = parentFixture();
  fixture.forms.receive(watch);
  assert.deepEqual(fixture.sent[0], { document: doc, epoch: 1, forms: true, submits: false });
  fixture.child("FormOffer", proposal);
  assert.equal(fixture.events.length, 1);
  fixture.forms.receive({ Take: { ticket: 1 } });
  assert.deepEqual(fixture.events.at(-1), { Refused: { ticket: 1, reason: "Unsupported" } });
  assert.ok(!fixture.messages.includes("FormTake"));
});

test("a submitted login reaches the shell once, only after Take", () => {
  const { forms, child, events, sent, bodies, packets, messages } = offered();
  assert.deepEqual(events, [
    { Capabilities: { fill: false, capture: false, submits: true, frames: false } },
    { Submitted: { ticket: 1, source: { ...login, document: doc } } },
  ]);
  // A login that arrives without consent goes nowhere.
  const early = typedLogin();
  child("FormLogin", { ticket: 1, ...early });
  assert.ok(early.bytes.every(b => b === 0));
  assert.equal(events.length, 2);

  forms.receive({ Take: { ticket: 1 } });
  forms.receive({ Take: { ticket: 1 } });
  assert.deepEqual(events.pop(), { Refused: { ticket: 1, reason: "Stale" } });
  assert.equal(messages.filter(name => name === "FormTake").length, 1);
  assert.deepEqual(sent.at(-1),
    { epoch: 1, id: 7, ticket: 1, roles: ["Username", "CurrentPassword"] });
  const reply = typedLogin(), lengths = structuredClone(reply.lengths);
  child("FormLogin", { ticket: 1, ...reply });
  assert.deepEqual(events.at(-1), { Values: { ticket: 1, lengths } });
  assert.deepEqual(bodies, [userCanary + secretCanary]);
  assert.ok(!JSON.stringify(events).includes("canary"));
  assert.ok(reply.bytes.every(b => b === 0) && packets.at(-1).subarray(8).every(b => b === 0));
  child("FormLogin", { ticket: 1, ...typedLogin() });
  forms.receive({ Take: { ticket: 1 } });
  assert.equal(bodies.length, 1);
});

test("a new offer replaces the previous one and never reuses its ticket", () => {
  const { forms, child, events, sent, messages } = offered();
  child("FormOffer", { ...proposal, id: 8 });
  assert.equal(events.at(-1).Submitted.ticket, 2);
  assert.deepEqual(sent.at(-1), { epoch: 1, id: 7 });
  assert.equal(messages.at(-1), "FormForget");
  forms.receive({ Take: { ticket: 1 } });
  assert.deepEqual(events.at(-1), { Refused: { ticket: 1, reason: "Stale" } });
  forms.receive({ ...submits });
  child("FormOffer", proposal, 2);
  assert.equal(events.at(-1).Submitted.ticket, 3);
});

test("navigation, focus loss, expiry and dismissal discard a typed login", () => {
  const changes = [
    ({ forms }) => forms.stop(),
    ({ forms }) => forms.moved(false),
    ({ forms }) => forms.inspect(),
    ({ forms }) => { forms.focus(false); forms.focus(true); },
    ({ forms }) => forms.receive(submits),
    ({ forms }) => forms.receive({ Watch: { ...submits.Watch, submits: false } }),
    ({ forms }) => forms.receive({ Drop: { ticket: 1 } }),
    ({ advance }) => advance(120000),
    ({ timer }) => timer().call(),
  ];
  for (const taken of [false, true]) for (const change of changes) {
    const fixture = offered();
    if (taken) fixture.forms.receive({ Take: { ticket: 1 } });
    change(fixture);
    if (!taken) fixture.forms.receive({ Take: { ticket: 1 } });
    const late = typedLogin();
    fixture.child("FormLogin", { ticket: 1, ...late });
    assert.ok(late.bytes.every(b => b === 0));
    assert.ok(!fixture.events.some(event => event.Values), String(change));
    assert.ok(fixture.messages.includes("FormStop") || fixture.messages.includes("FormForget") ||
      taken, String(change));
  }
  for (const change of [
    ({ browser, page }) => { browser.browsingContext.currentWindowGlobal = { ...page }; },
    ({ browser }) => { browser.securityUI.state |= 2; },
    ({ browser }) => { browser.loading = true; },
  ]) {
    const fixture = offered();
    change(fixture);
    fixture.forms.receive({ Take: { ticket: 1 } });
    assert.ok(!fixture.messages.includes("FormTake"));
    assert.deepEqual(fixture.events.at(-1), { Refused: { ticket: 1, reason: "Stale" } });
  }
  assert.equal(offered().timer().delay, 120000);
});

test("an offer survives an address change in the same document only", () => {
  const { forms, messages } = offered();
  forms.moved(true);
  forms.receive({ Take: { ticket: 1 } });
  assert.equal(messages.at(-1), "FormTake");
  // A chosen fill target is still revoked, as before.
  const fill = parentFixture();
  fill.forms.receive(watch);
  fill.forms.moved(true);
  assert.equal(fill.messages.at(-1), "FormStop");
});

test("malformed offers and logins are not passed on", () => {
  for (const change of [
    { id: 0 }, { remaining: 0 }, { remaining: 120001 }, { remaining: null }, { source: null },
    { source: { ...login, purpose: "Username" } }, { source: { ...login, purpose: "NewAccount" } },
    { source: { ...login, fields: [field] } }, { source: { ...login, fields: [field, field] } },
    { source: { ...login, fields: [field, password, { ...field, id: 9 }] } },
    { source: { ...login, fields: [field, { ...password, role: "Code" }] } },
  ]) {
    const fixture = parentFixture();
    fixture.forms.receive(submits);
    fixture.child("FormOffer", { ...proposal, ...change });
    assert.equal(fixture.events.length, 1, JSON.stringify(change));
    assert.equal(fixture.messages.at(-1), "FormForget");
  }
  const extra = parentFixture();
  extra.forms.receive(submits);
  extra.child("FormOffer", { ...proposal, source: {
    ...login, document: { origin: "https://other.test" }, password: "canary",
    fields: [{ ...field, value: "canary" }, password],
  } });
  assert.deepEqual(extra.events[1].Submitted.source, { ...login, document: doc });
  for (const change of [
    {}, { lengths: [["Username", 1], ["CurrentPassword", 1]] },
    { lengths: [["Username", 0], ["CurrentPassword", 37]] },
    { lengths: [["Username", 17], ["NewPassword", 20]] }, { bytes: undefined },
  ]) {
    const fixture = offered();
    fixture.forms.receive({ Take: { ticket: 1 } });
    fixture.child("FormLogin",
      Object.keys(change).length ? { ticket: 1, ...typedLogin(), ...change } : { ticket: 1 });
    assert.deepEqual(fixture.events.at(-1), { Refused: { ticket: 1, reason: "Stale" } });
  }
});

test("the child announces metadata and releases the login to one parent request", () => {
  const { actor, shared, send } = childFixture({ forms: false, submits: true });
  const messages = [], sent = [];
  actor.sendAsyncMessage = (name, data) => {
    messages.push([name, structuredClone(data)]);
    sent.push(data);
  };
  shared.login = { username: userCanary, password: secretCanary };
  shared.offer(proposal);
  assert.deepEqual(messages, [["FormOffer", { epoch: 1, ...proposal }]]);
  const request = { id: 7, ticket: 1, roles: ["Username", "CurrentPassword"] };
  send("FormTake", { ...request, epoch: 2 });
  assert.equal(messages.length, 1);
  send("FormTake", request);
  const reply = typedLogin();
  assert.deepEqual(messages[1], ["FormLogin", { epoch: 1, ticket: 1, ...reply }]);
  assert.ok(sent[1].bytes.every(b => b === 0));
  send("FormTake", request);
  assert.deepEqual(messages[2], ["FormLogin", { epoch: 1, ticket: 1 }]);
  send("FormForget", { id: 7 });
  assert.deepEqual(shared.dropped, [7]);
  send("FormStop");
  assert.equal(shared.offer, null);
});

test("a replaced or moved document cannot offer or release a login", () => {
  for (const change of [
    ({ actor }) => { actor.manager.isCurrentGlobal = false; },
    ({ actor }) => { actor.manager.innerWindowId++; },
    ({ actor }) => { actor.browsingContext.parent = {}; },
    ({ actor }) => { actor.contentWindow.isSecureContext = false; },
    ({ actor }) => { actor.browsingContext.docShell.isNavigating = true; },
    ({ actor }) => actor.handleEvent({ type: "pagehide", isTrusted: true }),
  ]) {
    const fixture = childFixture({ forms: false, submits: true });
    const { actor, shared, send } = fixture, { offer } = shared, messages = [];
    actor.sendAsyncMessage = (name, data) => messages.push(data);
    shared.login = { username: userCanary, password: secretCanary };
    change(fixture);
    assert.equal(shared.guard(), false);
    offer(proposal);
    assert.deepEqual(messages, []);
    send("FormTake", { id: 7, ticket: 1, roles: ["Username", "CurrentPassword"] });
    assert.ok(messages.every(data => !data.bytes));
  }
});

test("only a same-document navigation keeps the submission watch", () => {
  for (const [request, sameDocument, kept] of [
    [{ forms: false, submits: true }, true, true], [{ forms: false, submits: true }, false, false],
    [{ forms: true, submits: false }, true, false], [{ forms: true, submits: true }, true, true],
    [{ forms: true, submits: true }, false, false],
  ]) {
    const { actor, send, put } = childFixture(request);
    if (request.forms) assert.equal(send("FormPrepare", prepare.Prepare), true);
    actor.formOwner.cancel({ destination: { sameDocument } });
    assert.equal(!!actor.formOwner, kept);
    // The field that was chosen at the old address is never written.
    assert.equal(put(), "Refused");
  }
});

const box = {
  revision: 1, field: field.id, x: -4, y: 12, width: 240, height: 32,
  view_width: 1280, view_height: 720,
};
const both = { Watch: { generation: 1, forms: true, submits: true } };

test("the child passes a box on only from the document it watches", () => {
  const { actor, shared, send } = childFixture();
  const sent = [];
  actor.sendAsyncMessage = (name, data) => sent.push([name, structuredClone(data)]);
  shared.box(box);
  assert.deepEqual(sent, [["FormField", { epoch: 1, box }]]);
  actor.manager.innerWindowId++;
  shared.box(box);
  shared.report({});
  actor.manager.innerWindowId--;
  send("FormStop");
  shared.box(box);
  assert.equal(sent.length, 1);
  assert.equal(childFixture({ forms: false, submits: true }).shared.box, undefined);
});

test("the child describes a combined watch again when the parent asks", () => {
  for (const [request, watches] of [
    [{ forms: true, submits: true }, 2], [{ forms: true, submits: false }, 2],
    [{ forms: false, submits: true }, undefined],
  ]) {
    const { actor, shared, send, put } = childFixture(request);
    if (request.forms) assert.equal(send("FormPrepare", prepare.Prepare), true);
    send("FormRenew", { epoch: 2 });
    assert.equal(shared.watches, request.forms ? 1 : undefined);
    send("FormRenew");
    assert.equal(shared.watches, watches);
    assert.equal(put(), "Refused");
    actor.manager.isCurrentGlobal = false;
    send("FormRenew");
    assert.equal(shared.watches, watches);
  }
});

test("a box reaches the shell only for the focused field of the current report", () => {
  const { forms, report, child, events, page } = parentFixture();
  forms.receive(watch);
  child("FormField", { box });
  assert.equal(events.length, 1);
  report();
  child("FormField", { box: { ...box, value: "canary", document: { origin: "https://other.test" } } });
  assert.deepEqual(events.at(-1), { Field: { document: doc, ...box } });
  assert.deepEqual(Object.keys(events.at(-1).Field), ["document", "revision", "field", "x", "y",
    "width", "height", "view_width", "view_height"]);
  for (const change of [
    { revision: 2 }, { revision: 0 }, { field: 9 }, { field: 0 }, { x: 0.5 }, { y: "12" },
    { x: (1 << 20) + 1 }, { y: -(1 << 20) - 1 }, { width: 0 }, { height: 16385 },
    { view_width: 0 }, { view_height: null }, { width: undefined },
  ]) {
    child("FormField", { box: { ...box, ...change } });
    assert.equal(events.length, 3, JSON.stringify(change));
  }
  child("FormField", {});
  child("FormField", { box }, 2);
  child("FormField", { box }, 1, { ...page });
  assert.equal(events.length, 3);
  child("FormField", { box: { ...box, x: 1 << 20, y: -(1 << 20), width: 16384 } });
  assert.equal(events.length, 4);
  forms.focus(false);
  child("FormField", { box });
  assert.equal(events.length, 4);
});

test("no box leaves a watch without forms, an unfocused form or an overflowing report", () => {
  const silent = offered();
  silent.child("FormField", { box });
  assert.equal(silent.events.length, 2);
  for (const change of [{ overflow: true }, { forms: [] }]) {
    const { forms, child, events } = parentFixture();
    forms.receive(watch);
    child("FormReport", { report: { revision: 1, overflow: false, forms: [{
      id: target.id, purpose: target.purpose, focused: null, fields: [field],
    }], ...change } });
    child("FormField", { box });
    assert.ok(!events.some(event => event.Field), JSON.stringify(change));
  }
});

test("a combined watch keeps its offer across an address change in the same document", async () => {
  const fixture = parentFixture();
  const { forms, report, child, events, messages, sent, release } = fixture;
  forms.receive(both);
  report();
  child("FormOffer", proposal);
  const ready = forms.receive(prepare);
  release(true);
  await ready;
  assert.deepEqual(events.at(-1), { Prepared: prepare.Prepare });

  forms.moved(true);
  assert.ok(!messages.includes("FormStop"));
  assert.equal(messages.at(-1), "FormRenew");
  assert.deepEqual(sent.at(-1), { epoch: 1 });
  // The field chosen at the old address is revoked, and so is its report.
  assert.deepEqual(events.at(-1), { Refused: { ticket: 1, reason: "Stale" } });
  await forms.receive(fill, new Uint8Array(4));
  await forms.receive({ Prepare: { ticket: 2, target } });
  assert.deepEqual(events.at(-1), { Refused: { ticket: 2, reason: "Stale" } });
  assert.ok(!messages.includes("FormFill"));
  child("FormField", { box });
  assert.ok(!events.some(event => event.Field));

  // The same document may repeat its revision once, and then place the box.
  const before = events.length;
  report();
  assert.deepEqual(events.at(-1).Forms.document, doc);
  report();
  assert.equal(events.length, before + 1);
  child("FormField", { box });
  assert.deepEqual(events.at(-1), { Field: { document: doc, ...box } });
  const again = forms.receive({ Prepare: { ticket: 3, target } });
  release(true);
  await again;
  assert.deepEqual(events.at(-1), { Prepared: { ticket: 3, target } });

  forms.receive({ Take: { ticket: 1 } });
  assert.equal(messages.at(-1), "FormTake");
});

test("a write that an address change interrupts is reported as partial", async () => {
  const { forms, report, release, events } = parentFixture();
  forms.receive(both);
  report();
  const ready = forms.receive(prepare);
  release(true);
  await ready;
  const done = forms.receive(fill, new Uint8Array(4));
  forms.moved(true);
  release("Filled");
  await done;
  assert.deepEqual(events.at(-1), { Refused: { ticket: 1, reason: "Partial" } });
  assert.ok(!events.some(event => event.Filled));
});

test("a combined watch ends with its document, its focus or its permission", () => {
  for (const change of [
    ({ forms }) => forms.moved(false),
    ({ forms }) => forms.stop(),
    ({ forms }) => forms.focus(false),
    ({ forms }) => forms.inspect(),
    ({ forms }) => forms.receive({ Watch: { generation: 1, forms: false, submits: false } }),
  ]) {
    const fixture = parentFixture();
    fixture.forms.receive(both);
    fixture.report();
    fixture.child("FormOffer", proposal);
    fixture.forms.moved(true);
    change(fixture);
    assert.ok(fixture.messages.includes("FormStop"), String(change));
    const count = fixture.events.length;
    fixture.report();
    fixture.child("FormField", { box });
    assert.equal(fixture.events.length, count);
    fixture.forms.focus(true);
    fixture.forms.receive({ Take: { ticket: 1 } });
    assert.ok(!fixture.messages.includes("FormTake"));
  }
  // A replaced document or a broken connection only silences the old page.
  for (const change of [
    ({ browser, page }) => { browser.browsingContext.currentWindowGlobal = { ...page }; },
    ({ browser }) => { browser.securityUI.state |= 2; },
    ({ page }) => { page.documentPrincipal.originNoSuffix = "https://other.test"; },
    ({ browser }) => { browser.currentURI = { spec: "https://other.test/" }; },
  ]) {
    const fixture = parentFixture();
    fixture.forms.receive(both);
    fixture.forms.moved(true);
    change(fixture);
    const count = fixture.events.length;
    fixture.report();
    fixture.child("FormField", { box });
    assert.equal(fixture.events.length, count, String(change));
  }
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
