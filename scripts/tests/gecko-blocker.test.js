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
      prefs: { getBoolPref: () => false },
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
  assert.deepEqual(emitted.slice(2), [
    { Filtering: { blocked: 2 } },
    { Filtering: { blocked: 0 } },
  ]);
});
