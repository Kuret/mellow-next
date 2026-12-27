// Install only the pinned, Mozilla-signed extension in this disposable
// browser. Every renderer gets its own storage and extension process.
async function prepareBrowser(view) {
  const { AddonManager } = ChromeUtils.importESModule(
    "resource://gre/modules/AddonManager.sys.mjs",
  );
  const { ExtensionParent } = ChromeUtils.importESModule(
    "resource://gre/modules/ExtensionParent.sys.mjs",
  );
  const id = "uBlock0@raymondhill.net";
  const file = Services.dirsvc.get("GreD", Ci.nsIFile);
  file.append("mellow-ubo.xpi");
  const sha256 = await IOUtils.computeHexDigest(file.path, "sha256");
  if (
    sha256 !==
    "8e2ab7a53250b3543318fe5bf98c5017333296b5d24d6070add67142818d10fe"
  ) {
    throw new Error("The uBlock Origin package failed its integrity check.");
  }
  const install = await AddonManager.getInstallForFile(file);
  if (
    install.addon?.id !== id ||
    install.addon.version !== "1.78.2" ||
    !Number.isInteger(install.addon.signedState) ||
    install.addon.signedState < AddonManager.SIGNEDSTATE_SIGNED
  ) {
    throw new Error(
      "The signed copy of uBlock Origin is missing or incompatible.",
    );
  }
  const addon = await install.install();
  const policy = WebExtensionPolicy.getByID(id);
  await policy?.readyPromise;
  const extension = WebExtensionPolicy.getByID(id)?.extension;
  if (!addon.isActive || !extension)
    throw new Error("uBlock Origin could not start.");
  const action =
    ExtensionParent.apiManager.global.browserActionFor(extension).action;
  // This version changes its global icon to -loading while it compiles
  // its rules. It restores the normal icon after starting network observers.
  // Never confuse the manifest icon before startup with the ready state.
  let loading = false;
  for (let i = 0; i < 900 && !closed; ++i) {
    const path = action.getIcon()?.[16];
    if (path?.endsWith("/icon_16-loading.png")) loading = true;
    else if (loading && path?.endsWith("/icon_16.png")) {
      browser.focus();
      view.wake();
      return {
        check() {
          if (
            !WebExtensionPolicy.getByID(id)?.active ||
            extension.hasShutdown
          ) {
            quit(new Error("uBlock Origin stopped."));
          }
        },
      };
    }
    await pause(13);
  }
  throw new Error("uBlock Origin did not finish loading its filters.");
}
