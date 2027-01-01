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
    let watches = 0, writes = 0, now = 0;
    class Document {
        documentElement = {};
        visibilityState = "visible";
        hasFocus() { return true; }
    }
    const document = new Document();
    const api = {
        watch(report) { watches++; report({revision: 1, forms: [], overflow: false}); },
        stop() {},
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
        watch: (verifyFrame = true) => install(JSON.stringify({session, origin, verifyFrame})),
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
