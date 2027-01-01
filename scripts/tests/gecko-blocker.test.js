"use strict";
const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const source = fs.readFileSync(
  path.resolve(__dirname, "../../helpers/gecko/protection.js"),
  "utf8",
);

test("a single pipe read cannot bypass a pending or failed policy", async () => {
  for (const success of [true, false]) {
    const seen = [];
    let release;
    const receive = vm.runInNewContext(source + "\ngated(blocker, control)", {
      closed: false,
      blocker: {
        rules: () =>
          new Promise(
            (resolve, reject) => (release = success ? resolve : reject),
          ),
      },
      control: (data) => seen.push(data),
      Services: { startup: { quit: (_, code) => seen.push(code) } },
      Ci: { nsIAppStartup: {} },
      logFailure() {},
    });
    receive({ Rules: {} });
    receive({ Prepare: 1 });
    receive({ Open: { id: 1 } });
    assert.deepEqual(seen, []);
    release();
    await new Promise(setImmediate);
    assert.deepEqual(
      seen,
      success ? [{ Prepare: 1 }, { Open: { id: 1 } }] : [226],
    );
  }
});

test("each view gets its generation and only its committed document's totals", async () => {
  const root = "resource:///mellow-blocker/";
  const channel = { send: async () => true };
  const extension = {
    rootURI: { spec: root },
    mellow: channel,
    tabManager: { getWrapper: (id) => ({ id }) },
  };
  const addon = {
    version: "1",
    hidden: true,
    isActive: true,
    isBuiltin: true,
    isPrivileged: true,
    getResourceURI: () => ({ spec: root }),
  };
  const host = { browsingContext: { current: "first" } };
  const blocker = await vm.runInNewContext(source + "\ninstallBlocker()", {
    ChromeUtils: {
      importESModule: () => ({
        AddonManager: {
          getAddonByID: async (id) =>
            id === "blocker@mellownext.app" ? addon : null,
          maybeInstallBuiltinAddon() {},
        },
        WebNavigationFrames: { getDocumentId: (ctx) => ctx.current },
      }),
    },
    dump() {},
    WebExtensionPolicy: {
      getByID: (id) => (id === "blocker@mellownext.app" ? { extension } : null),
    },
    fetch: async () => ({ json: () => addon }),
    Ci: {},
    Services: {
      io: {
        getProtocolHandler: () => ({
          QueryInterface: () => ({ resolveURI: (x) => x }),
        }),
        newURI: (x) => x,
      },
      prefs: { getBoolPref: () => true },
      env: { get: () => "C:\\Test\\ublock/library.json" },
    },
  });
  const emitted = [];
  const base = "f".repeat(64);
  await blocker.rules({ base, generation: 1 });
  const view = blocker.bind(
    { gBrowser: { getTabForBrowser: () => 42 }, addEventListener() {} },
    host,
    (e) => emitted.push(e),
  );
  await view.ready;
  await blocker.rules({ base, generation: 2 });
  const counts = (documentId, blocked) =>
    channel.report(42, { documentId, event: { Filtering: { blocked } } });
  counts("first", 2);
  assert.deepEqual(structuredClone(emitted), [
    { RulesApplied: 1 },
    { RulesApplied: 2 },
  ]);
  view.committed();
  host.browsingContext.current = "second";
  counts("second", 0);
  view.committed();
  counts("first", 99);
  channel.send = async () => ({
    failure: "MELLOW_BLOCKING_LIBRARY NotFoundError",
  });
  await assert.rejects(
    blocker.rules({ base, generation: 3 }),
    /MELLOW_BLOCKING_LIBRARY NotFoundError .*ublock\/library.json/,
  );
  assert.deepEqual(emitted.slice(2), [
    { Filtering: { blocked: 2 } },
    { Filtering: { blocked: 0 } },
  ]);
});

test("the helper accepts the full private overlay and rejects oversized lines", () => {
  const host = fs.readFileSync(
    path.resolve(__dirname, "../../helpers/gecko/host.js"),
    "utf8",
  );
  const section = host.slice(
    host.indexOf("function listenForCommands("),
    host.indexOf("// Wait for both the extension"),
  );
  const seen = [];
  const socket = {};
  vm.runInNewContext(section + "\nlistenForCommands(receive)", {
    socket,
    closed: false,
    decode: new TextDecoder(),
    encode: new TextEncoder(),
    deferred: [],
    receive: (data) => seen.push(data),
    quit: (error) => {
      throw error;
    },
  });
  const overlay = {
    enabled: true,
    trusted: false,
    rules: ("!" + "a".repeat(4094) + "\n").repeat(12),
    sites: Array.from({ length: 2000 }, (_, i) => ({
      host: "offers" + i + ".newspaper.example.nl",
      exact: true,
      on: false,
    })),
  };
  const full = JSON.stringify({
    Rules: { generation: 1, base: "a".repeat(64), overlay },
  });
  const send = (s) => socket.ondata({ data: Buffer.from(s) });
  const line = full.padEnd(257 * 1024 - 1, " ");
  send(line.slice(0, 200000));
  send(line.slice(200000) + "\n");
  assert.deepEqual(structuredClone(seen[0].Rules.overlay), overlay);
  assert.throws(() => send(line + " \n"), /too large/);
});

test("every authenticated startup interleaving releases exactly one first navigation", async () => {
  const host = fs.readFileSync(
    path.resolve(__dirname, "../../helpers/gecko/host.js"),
    "utf8",
  );
  for (const action of [
    { Open: { id: 1 } },
    { Web: { Load: "https://a.test/" } },
  ]) {
    for (const phase of ["connect", "hello", "install", "ready", "after"]) {
      const socket = {};
      const seen = [];
      let release;
      const listen = vm.runInNewContext(
        source +
          "\n" +
          host.slice(host.indexOf("function listenForCommands(")) +
          "\n() => listenForCommands(gated(blocker, control))",
        {
          socket,
          manager: !!action.Open,
          closed: false,
          decode: new TextDecoder(),
          encode: new TextEncoder(),
          blocker: {
            rules: () => new Promise((resolve) => (release = resolve)),
          },
          control: (data) => seen.push(data),
          quit: (error) => {
            throw error;
          },
        },
      );
      const write = (data) =>
        socket.ondata({
          data: new TextEncoder().encode(JSON.stringify(data) + "\n"),
        });
      // The host can queue an Open before connection. Its wire order always
      // starts with Rules, including in the first authenticated socket read.
      if (phase !== "connect") listen();
      write({ Rules: {} });
      if (phase === "hello" || phase === "connect") write(action);
      if (phase === "connect") listen();
      await Promise.resolve();
      if (phase === "install") write(action);
      assert.deepEqual(seen, []);
      release();
      if (phase === "ready") write(action);
      await new Promise(setImmediate);
      if (phase === "after") write(action);
      assert.deepEqual(structuredClone(seen), [action], phase);
    }
  }
});

test("failed Space binding reports 226 before closing without a load", async () => {
  const { source: profile } = require("./gecko-window.js");
  const messages = [],
    replies = [];
  const child = {
    addEventListener() {},
    close() {
      this.closed = true;
    },
  };
  const receive = vm.runInNewContext(
    profile + "\nprofileController(blocker, new Map(), null, null, spare)",
    {
      blocker: { installed: () => true },
      spare: { take: async () => child, touch() {} },
      socket: {
        readyState: "open",
        send: (data) => replies.push(Buffer.from(data)),
      },
      encode: new TextEncoder(),
      closed: false,
      inspectable: false,
      nativeWayland: false,
      textureHandshake: false,
      guardTabs() {},
      web: () => true,
      quit: assert.fail,
      logFailure() {},
      Services: {
        prefs: { setBoolPref() {} },
        scriptloader: { loadSubScript() {} },
      },
      ChromeUtils: {
        importESModule: () => ({
          bindView(child, view) {
            const handle = (msg) => messages.push(msg);
            handle.ready = Promise.reject(new Error("space"));
            view.ready(child, handle);
          },
        }),
      },
    },
  );
  const url = "https://example.test/first";
  receive({ Open: { id: 5, space: 3, url } });
  receive({ Send: { id: 5, command: { Web: { Load: url } } } });
  await new Promise(setImmediate);
  assert.deepEqual(messages, []);
  assert.equal(child.closed, true);
  assert.equal(replies.length, 2);
  assert.equal(replies[0].readUInt32LE(0), 5);
  assert.equal(replies[0].toString("ascii", 4, 8), "MLE1");
  assert.deepEqual(JSON.parse(replies[0].subarray(12)), {
    Failure: { url, code: 226 },
  });
  assert.equal(replies[1].readUInt32LE(4), 5);
});
