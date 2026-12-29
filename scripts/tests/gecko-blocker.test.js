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
const digest =
  "8e2ab7a53250b3543318fe5bf98c5017333296b5d24d6070add67142818d10fe";
const root = { spec: "jar:file:///profile/extensions/" + id + ".xpi!/" };
const extension = {
  id,
  rootURI: root,
  getURL: (file) => "moz-extension://active/" + file,
};
const signed = { id, version: "1.78.2", signedState: 2 };
const installed = {
  ...signed,
  isActive: true,
  scope: 1,
  getResourceURI: () => root,
};
const normal = { 16: extension.getURL("img/icon_16.png") };
const loading = { 16: extension.getURL("img/icon_16-loading.png") };

function harness({
  steps = [normal],
  active = true,
  saved,
  bundled = signed,
  activeExtension = extension,
  profileDigest = digest,
  bundleDigest = digest,
}) {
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
  const policy = { extension: activeExtension, active };
  let installs = 0;
  const api = {
    AddonManager: {
      SIGNEDSTATE_SIGNED: 2,
      SCOPE_PROFILE: 1,
      getInstallForFile: () => ({
        addon: bundled,
        async install() {
          ++installs;
          return installed;
        },
      }),
      getAddonByID: (key) => {
        assert.equal(key, id);
        return saved;
      },
    },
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
    Services: {
      dirsvc: {
        get: (name) => ({
          path: name === "ProfD" ? "/profile" : "/runtime",
          append(part) {
            this.path += "/" + part;
          },
        }),
      },
      io: { newFileURI: (file) => ({ spec: "file://" + file.path }) },
    },
    Ci: {},
    IOUtils: {
      computeHexDigest: async (file) => {
        if (file === "/runtime/mellow-ubo.xpi") return bundleDigest;
        assert.equal(file, "/profile/extensions/" + id + ".xpi");
        return profileDigest;
      },
    },
    closed: false,
    pause: async () => {
      if (index >= steps.length) throw Error("not ready");
      step();
    },
  });
  return { run, index: () => index, installs: () => installs };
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
test("a verified profile skips reinstall but still waits for the filters", async () => {
  const { run, index, installs } = harness({
    saved: installed,
    steps: [null, loading, normal],
  });
  assert.equal((await run()).extension, extension);
  assert.equal(index(), 3);
  assert.equal(installs(), 0);
});

test("only a matching active profile install can be reused", async () => {
  for (const saved of [
    null,
    { ...installed, id: "another" },
    { ...installed, isActive: false },
    { ...installed, temporarilyInstalled: true },
    { ...installed, scope: 2 },
    { ...installed, version: "1.78.0" },
    { ...installed, signedState: 1 },
    { ...installed, signedState: undefined },
    {
      ...installed,
      getResourceURI: () => ({ spec: "jar:file:///other.xpi!/" }),
    },
  ]) {
    const { run, installs } = harness({ saved });
    await run();
    assert.equal(installs(), 1);
  }
});

test("a live profile cannot mask a broken signature, digest or mismatched policy", async () => {
  for (const settings of [
    { bundled: { ...signed, signedState: 0 } },
    { bundled: { ...signed, version: "1.78.0" } },
    { bundleDigest: "mismatch" },
    { profileDigest: "mismatch" },
    { activeExtension: { ...extension, rootURI: { spec: "file:///other" } } },
  ]) {
    await assert.rejects(harness({ ...settings, saved: installed }).run);
  }
});
