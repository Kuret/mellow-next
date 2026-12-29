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
const id = "uBlock0@raymondhill.net";
const extension = { id, getURL: (file) => "moz-extension://active/" + file };
const normal = { 16: extension.getURL("img/icon_16.png") };
const loading = { 16: extension.getURL("img/icon_16-loading.png") };

function harness({ steps, active = true }) {
  // Gecko inherits the manifest icon. Only a global browserAction.setIcon
  // assigns a property to this object. A tab-specific icon is unrelated.
  const globals = Object.create({ icon: normal });
  const action = {
    getContextData(target) {
      assert.equal(target, null);
      return globals;
    },
    getIcon: (details) => (details?.tabId ? normal : globals.icon),
  };
  const policy = { extension, active };
  const install = {
    addon: { id, version: "1.78.2", signedState: 2 },
    install: async () => ({ isActive: true }),
  };
  const api = {
    AddonManager: { SIGNEDSTATE_SIGNED: 2, getInstallForFile: () => install },
    ExtensionParent: {
      apiManager: { global: { browserActionFor: () => ({ action }) } },
    },
  };
  let index = 0;
  function step() {
    const value = steps[index++];
    if (value) globals.icon = value;
    else delete globals.icon;
  }
  step();
  const run = vm.runInNewContext(source + "\ninstallBlocker", {
    ChromeUtils: { importESModule: () => api },
    WebExtensionPolicy: { getByID: () => policy },
    Services: { dirsvc: { get: () => ({ append() {} }) } },
    Ci: {},
    IOUtils: {
      computeHexDigest: async () =>
        "8e2ab7a53250b3543318fe5bf98c5017333296b5d24d6070add67142818d10fe",
    },
    closed: false,
    pause: async () => {
      if (index >= steps.length) throw Error("not ready");
      step();
    },
  });
  return { run, index: () => index };
}

test("a late first check sees the completed global icon change", async () => {
  const { run } = harness({ steps: [normal] });
  assert.equal((await run()).extension, extension);
});

test("an inherited manifest icon never proves that filtering has started", async () => {
  const { run, index } = harness({
    steps: [null, loading, null, normal],
  });
  await run();
  assert.equal(index(), 4);
});

test("a different icon origin or a stopped extension cannot mark a page ready", async () => {
  const other = { 16: "moz-extension://other/img/icon_16.png" };
  for (const settings of [
    { steps: [loading, other] },
    { steps: [loading] },
    { steps: [null] },
    { steps: [normal], active: false },
  ]) {
    await assert.rejects(harness(settings).run);
  }
});
