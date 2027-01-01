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

function files(OS, library, dir) {
  const inputs = { MELLOW_BLOCKING_LIBRARY: library, MELLOW_BLOCKING_DIR: dir };
  const seen = [];
  const windows = OS === "WINNT";
  const Experiment = vm.runInNewContext(source + "\nmellow", {
    ExtensionAPI: class {},
    ExtensionCommon: {
      EventManager: class {
        api() {}
      },
    },
    Services: { appinfo: { OS }, env: { get: (name) => inputs[name] } },
    PathUtils: {
      isAbsolute(path) {
        seen.push(path);
        return windows
          ? path.startsWith("C:\\") && !path.includes("/")
          : path.startsWith("/");
      },
      join: (path, leaf) => path + (windows ? "\\" : "/") + leaf,
    },
    IOUtils: {
      async read(path) {
        seen.push(path);
        return new Uint8Array([0]);
      },
    },
  });
  const extension = {
    id: "blocker@mellownext.app",
    isPrivileged: true,
    addonData: { builtIn: true },
  };
  return { api: new Experiment().getAPI({ extension }).mellow, seen };
}

test("Windows package paths are native before either Gecko file API sees them", async () => {
  const { api, seen } = files(
    "WINNT",
    "C:\\Mellow\\blocking\\ublock/library.json",
    "C:/Data\\lists",
  );
  const base = "d".repeat(64);
  await api.read("library");
  await api.read(base);
  assert.ok(seen.includes("C:\\Mellow\\blocking\\ublock\\library.json"));
  assert.ok(seen.includes("C:\\Data\\lists\\" + base + ".rules"));
  assert.ok(seen.every((path) => !path.includes("/")));
  await assert.rejects(api.read("../" + base), /digest/);
});

test("POSIX separators are preserved and relative paths stay forbidden", async () => {
  const { api, seen } = files(
    "Linux",
    "/opt/Mellow/ublock/library.json",
    "data",
  );
  await api.read("library");
  assert.ok(seen.includes("/opt/Mellow/ublock/library.json"));
  assert.equal(
    (await api.read("1".repeat(64))).failure,
    "MELLOW_BLOCKING_DIR path",
  );
});
