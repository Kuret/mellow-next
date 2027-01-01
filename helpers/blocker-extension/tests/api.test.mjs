import test from "node:test";
import assert from "node:assert/strict";
import vm from "node:vm";
import { readFileSync } from "node:fs";

const source = readFileSync(
  new URL("../extension/api.js", import.meta.url),
  "utf8",
);
const Experiment = vm.runInNewContext(source + "\nmellow", {
  ExtensionAPI: class {},
  ExtensionCommon: {
    EventManager: class {
      api() {}
    },
  },
});

test("GeckoView exposes the session through browser.documentGlobal", async () => {
  const name = "e".repeat(32);
  const settings = { unsafeSessionContextId: "private-space" };
  const browser = {
    documentGlobal: { name, moduleManager: { settings } },
    currentURI: { spec: "about:blank" },
  };
  const extension = {
    id: "blocker@mellownext.app",
    isPrivileged: true,
    addonData: { builtIn: true },
    tabManager: { get: (id) => id === 8 && { browser, incognito: true } },
  };
  const api = new Experiment().getAPI({ extension }).mellow;
  assert.deepEqual(structuredClone(await api.context(8)), {
    tabId: 8,
    session: name,
    private: true,
    blank: true,
    context: "private-space",
  });
  settings.unsafeSessionContextId = null;
  assert.equal((await api.context(8)).context, "");
});
