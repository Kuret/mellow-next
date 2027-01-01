// Exercise the lifecycle around the shared scanner without a live WKWebView.
// Only the fake scanner can count writes. It has no access to a browser.
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const test = require("node:test");
const vm = require("node:vm");

const origin = "https://login.test:8443";
const session = "18446744073709551614";
const ticket = "18446744073709551615";
const source = name => readFileSync(__dirname + "/" + name + ".js", "utf8");

function fixture(answer = () => "OK") {
    const window = new EventTarget();
    const navigation = Object.assign(new EventTarget(), { currentEntry: {} });
    let watches = 0, writes = 0, now = 0, submits = 0, offer, guard, placed, revision = 1;
    const held = new Map(), dropped = [];
    class Document {
        documentElement = {};
        visibilityState = "visible";
        hasFocus() { return true; }
    }
    const document = new Document();
    const api = {
        watch(report, box) {
            watches++;
            report({revision, forms: [], overflow: false});
            if (placed) box({revision, ...placed});
        },
        stop() { held.clear(); offer = null; },
        watchSubmits(onOffer, check) { submits++; offer = onOffer; guard = check; },
        take(id, check) {
            const login = held.get(id);
            held.delete(id);
            return login && check() === true ? login : null;
        },
        drop(id) { dropped.push(id); held.delete(id); },
        capture(_target, check) {
            return check() === true ? { username: "fixture-user", password: "fixture-password" } : null;
        },
        prepare() { return true; },
        fill(_target, values, guard) {
            if (!guard()) return "Refused";
            assert.deepEqual(Object.keys(values), ["Username"]);
            writes++;
            return "Filled";
        },
    };
    const world = vm.createContext({
        AbortController, Document, document, navigation,
        addEventListener: window.addEventListener.bind(window),
        location: { origin }, isSecureContext: true,
        Date: { now: () => now }, performance: { now: () => now },
        webkit: { messageHandlers: { mellowSignIn: { postMessage: answer } } },
        mellowForms: () => api,
    });
    vm.runInContext('self = top = globalThis; origin = location.origin;', world);
    const install = vm.compileFunction("return (async () => {" + source("sign_in") + "})();",
        ["mellowMeta"], { parsingContext: world });
    const execute = vm.compileFunction(source("sign_in_command"), ["mellowMeta", "mellowUsername"],
        { parsingContext: world });
    const send = (action, data = {}) => execute(JSON.stringify({ action, session, ticket, ...data }), "synthetic");
    return {
        navigation, document, window, world, send,
        watch: (verifyFrame = true, mode = { forms: true, submits: false }) =>
            install(JSON.stringify({session, origin, verifyFrame, ...mode})),
        // Stand in for the shared script after a trusted submission.
        submit(id = 1) {
            if (!offer || guard() !== true) return;
            held.clear();
            held.set(id, { username: "fixture-user", password: "fixture-password" });
            offer({ id, source: { revision: 4, id: 2 }, remaining: 90000.7 });
        },
        held, dropped,
        place(box, next = revision) { placed = box; revision = next; },
        watchers: () => submits,
        prepare: () => send("prepare", {target: {}, deadline: 60000}),
        fill: () => send("fill", {roles: ["Username"]}),
        expire: () => { now = 60000; },
        counts: () => [watches, writes],
    };
}

test("unverified top document, opaque origin and child frames cannot start a scan", async () => {
    const f = fixture(() => "Denied");
    assert.equal(await f.watch(), "Unsafe");
    assert.equal(await f.watch(false), "Unsafe");
    f.world.origin = "null";
    assert.equal(await f.watch(), "Unsafe");
    f.world.origin = origin;
    f.world.top = {};
    assert.equal(await f.watch(), "Unsafe");
    assert.deepEqual(f.counts(), [0, 0]);
});

test("dismissing during the native frame check wins over a late verification", async () => {
    let finish;
    const f = fixture(() => new Promise(resolve => { finish = resolve; }));
    const response = f.watch();
    f.send("stop");
    finish("OK");
    assert.equal(await response, "Unsafe");
    assert.deepEqual(f.counts(), [0, 0]);
});

test("a choice cannot survive focus loss, page replacement, cancellation or expiry", async () => {
    for (const change of [
        f => f.window.dispatchEvent(new Event("blur")),
        f => f.window.dispatchEvent(new Event("pagehide")),
        f => f.navigation.dispatchEvent(new Event("navigate")),
        f => { f.navigation.currentEntry = {}; },
        f => { f.document.documentElement = {}; },
        f => f.send("drop"),
        f => f.expire(),
    ]) {
        const f = fixture();
        await f.watch();
        assert.equal(f.prepare(), "Prepared");
        change(f);
        assert.equal(f.fill(), "Refused");
        assert.deepEqual(f.counts(), [1, 0]);
    }
});

test("the verified session and ticket must both match and are single-use", async () => {
    const f = fixture();
    await f.watch();
    assert.equal(f.prepare(), "Prepared");
    assert.equal(f.send("fill", {session: "1", roles: ["Username"]}), "Refused");
    assert.equal(f.send("fill", {ticket: "1", roles: ["Username"]}), "Refused");
    assert.equal(f.fill(), "Filled");
    assert.equal(f.fill(), "Refused");
    assert.deepEqual(f.counts(), [1, 1]);
});

test("GTK marks form selections private before dispatch and through dismissal", async () => {
    const f = fixture();
    const marker = Symbol.for("app.mellownext.document");
    f.world[marker] = { document: f.document, privateFields: false };
    await f.watch(false);
    assert.equal(f.prepare(), "Prepared");
    assert.equal(f.world[marker].privateFields, false);
    assert.equal(f.fill(), "Filled");
    f.send("stop");
    assert.equal(f.world[marker].privateFields, true);
});

test("a manual save reads one prepared form once, under the same limits as a fill", async () => {
    const f = fixture();
    await f.watch();
    assert.equal(f.send("capture"), "Refused");
    assert.equal(f.prepare(), "Prepared");
    assert.equal(f.send("capture", { ticket: "1" }), "Refused");
    assert.equal(f.send("capture"), "fixture-user\nfixture-password");
    assert.equal(f.send("capture"), "Refused");
    for (const change of [
        f => f.window.dispatchEvent(new Event("blur")),
        f => f.navigation.dispatchEvent(new Event("navigate")),
        f => { f.navigation.currentEntry = {}; },
        f => f.send("drop"),
        f => f.expire(),
    ]) {
        const f = fixture();
        await f.watch();
        assert.equal(f.prepare(), "Prepared");
        change(f);
        assert.equal(f.send("capture"), "Refused");
    }
    assert.deepEqual(f.counts(), [1, 0]);
});

const questions = { forms: false, submits: true };

test("save questions start only on request and never scan for a chooser", async () => {
    const f = fixture();
    await f.watch();
    assert.equal(f.watchers(), 0);
    const g = fixture(() => "Denied");
    assert.equal(await g.watch(true, questions), "Unsafe");
    assert.equal(g.watchers(), 0);
    const h = fixture();
    assert.equal(await h.watch(true, questions), "Watching");
    assert.equal(h.watchers(), 1);
    assert.deepEqual(h.counts(), [0, 0]);
});

test("an offer has no value and its login leaves once, after a matching take", async () => {
    for (const early of [true, false]) {
        const f = fixture();
        await f.watch(true, questions);
        if (early) f.submit();
        const read = f.send("read");
        if (!early) f.submit();
        const raw = await read;
        assert.deepEqual(JSON.parse(raw),
            { offer: { id: 1, source: { revision: 4, id: 2 }, remaining: 90000 } });
        assert.ok(!raw.includes("fixture"));
        assert.equal(f.send("take", { session: "1", offer: 1 }), "Refused");
        assert.equal(f.send("take", { offer: 2 }), "Refused");
        assert.equal(f.send("take", { offer: 1 }), "fixture-user\nfixture-password");
        assert.equal(f.send("take", { offer: 1 }), "Refused");
    }
});

test("a submitted login ends with its document, its focus or its dismissal", async () => {
    for (const change of [
        f => f.window.dispatchEvent(new Event("pagehide")),
        f => f.window.dispatchEvent(new Event("visibilitychange")),
        f => { f.world.Document.prototype.hasFocus = () => false; },
        f => { f.document.documentElement = {}; },
        f => { f.world.location.origin = "https://login.test"; },
        f => f.send("stop"),
        f => f.send("drop", { offer: 1 }),
        f => f.watch(true, questions),
    ]) {
        const f = fixture();
        await f.watch(true, questions);
        f.submit();
        await change(f);
        assert.equal(f.send("take", { offer: 1 }), "Refused");
        assert.equal(f.held.size, 0);
    }
});

test("dismissing an unread offer also removes its notice", async () => {
    const f = fixture();
    await f.watch(true, questions);
    f.submit();
    f.send("drop", { offer: 1 });
    assert.deepEqual(f.dropped, [1]);
    const read = f.send("read");
    f.submit(2);
    assert.equal(JSON.parse(await read).offer.id, 2);
});

test("an address change inside one document keeps the question but not a chooser", async () => {
    const f = fixture();
    await f.watch(true, questions);
    f.submit();
    f.navigation.currentEntry = {};
    for (const type of ["navigate", "currententrychange"])
        f.navigation.dispatchEvent(new Event(type));
    assert.equal(f.send("take", { offer: 1 }), "fixture-user\nfixture-password");

    const both = fixture();
    await both.watch(true, { forms: true, submits: true });
    both.submit();
    both.navigation.dispatchEvent(new Event("navigate"));
    assert.equal(both.send("take", { offer: 1 }), "Refused");
});

const both = { forms: true, submits: true };
const sameDocument = f => {
    const event = new Event("navigate");
    event.destination = { sameDocument: true };
    f.navigation.dispatchEvent(event);
    f.navigation.currentEntry = {};
    f.navigation.dispatchEvent(new Event("currententrychange"));
};
const placed = { field: 3, x: -4, y: 12, width: 240, height: 32, view_width: 1280, view_height: 720 };

test("a box follows its report and has nothing but integers", async () => {
    const f = fixture();
    f.place(placed);
    assert.deepEqual(JSON.parse(await f.watch()), { revision: 1, forms: [], overflow: false });
    const raw = await f.send("read");
    assert.deepEqual(JSON.parse(raw), { box: { revision: 1, ...placed } });
    assert.ok(Object.values(JSON.parse(raw).box).every(Number.isInteger));
    // Nothing else waits. The next answer is whatever is published next.
    const next = f.send("read");
    assert.equal(typeof next.then, "function");
    f.send("stop");
    assert.equal(await next, "Stopped");
});

test("a combined watch keeps its question and renews its forms after an address change", async () => {
    const f = fixture();
    f.place(placed);
    await f.watch(true, both);
    await f.send("read");
    f.submit();
    assert.equal(f.prepare(), "Prepared");
    sameDocument(f);
    // The field chosen at the old address is not written.
    assert.equal(f.fill(), "Refused");
    assert.equal(f.send("capture"), "Refused");
    assert.deepEqual(f.counts(), [1, 0]);

    f.place({ ...placed, y: 40 });
    assert.equal(f.send("renew", { session: "1" }), "Refused");
    assert.equal(f.send("renew"), "Renewed");
    assert.deepEqual(f.counts(), [2, 0]);
    assert.deepEqual(JSON.parse(await f.send("read")), { revision: 1, forms: [], overflow: false });
    assert.equal(JSON.parse(await f.send("read")).box.y, 40);
    assert.equal(JSON.parse(await f.send("read")).offer.id, 1);

    // A new choice at the new address works, and the question is still open.
    assert.equal(f.prepare(), "Prepared");
    assert.equal(f.fill(), "Filled");
    assert.equal(f.send("take", { offer: 1 }), "fixture-user\nfixture-password");
});

test("a choice made during an address change belongs to the address it was made at", async () => {
    const f = fixture();
    await f.watch(true, both);
    assert.equal(f.prepare(), "Prepared");
    f.navigation.currentEntry = {};
    assert.equal(f.fill(), "Refused");
    assert.equal(f.prepare(), "Refused");
    f.navigation.dispatchEvent(new Event("currententrychange"));
    f.navigation.transition = {};
    assert.equal(f.prepare(), "Refused");
    f.navigation.transition = null;
    assert.equal(f.prepare(), "Prepared");
    assert.equal(f.fill(), "Filled");
});

test("a newer report outdates a box that nobody read", async () => {
    const f = fixture();
    f.place(placed);
    await f.watch(true, both);
    f.place(null, 2);
    assert.equal(f.send("renew"), "Renewed");
    assert.equal(JSON.parse(await f.send("read")).revision, 2);
    const next = f.send("read");
    f.submit();
    assert.equal(JSON.parse(await next).offer.id, 1);
});

test("only a live combined watch renews, and a real replacement ends it", async () => {
    for (const mode of [{ forms: true, submits: false }, questions]) {
        const f = fixture();
        await f.watch(true, mode);
        const [watches] = f.counts();
        assert.equal(f.send("renew"), "Refused");
        assert.deepEqual(f.counts(), [watches, 0]);
    }
    for (const change of [
        f => f.navigation.dispatchEvent(new Event("navigate")),
        f => {
            const event = new Event("navigate");
            event.destination = { sameDocument: false };
            f.navigation.dispatchEvent(event);
        },
        f => f.window.dispatchEvent(new Event("pagehide")),
        f => f.window.dispatchEvent(new Event("visibilitychange")),
        f => f.send("stop"),
    ]) {
        const f = fixture();
        await f.watch(true, both);
        f.submit();
        sameDocument(f);
        change(f);
        assert.equal(f.send("renew"), "Refused");
        assert.equal(f.send("take", { offer: 1 }), "Refused");
        assert.equal(f.send("read"), "Stopped");
        assert.deepEqual(f.counts(), [1, 0]);
    }
    // A page that lost its focus, its root or its origin is not described again.
    for (const change of [
        f => { f.world.Document.prototype.hasFocus = () => false; },
        f => { f.document.documentElement = {}; },
        f => { f.world.location.origin = "https://login.test"; },
    ]) {
        const f = fixture();
        await f.watch(true, both);
        sameDocument(f);
        change(f);
        assert.equal(f.send("renew"), "Refused");
        assert.deepEqual(f.counts(), [1, 0]);
    }
});
