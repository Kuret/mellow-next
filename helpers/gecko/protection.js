// Every view in this profile uses the same pinned, Mozilla-signed extension.
async function installBlocker() {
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
  // A saved profile may have started its copy before this window opened.
  // Never reuse an extension outside this profile, even with the same ID.
  const path = Services.dirsvc.get("ProfD", Ci.nsIFile);
  path.append("extensions");
  path.append(id + ".xpi");
  const root = "jar:" + Services.io.newFileURI(path).spec + "!/";
  function current(addon) {
    return (
      addon?.isActive &&
      addon.scope === AddonManager.SCOPE_PROFILE &&
      !addon.temporarilyInstalled &&
      addon.id === id &&
      addon.version === install.addon.version &&
      Number.isInteger(addon.signedState) &&
      addon.signedState >= AddonManager.SIGNEDSTATE_SIGNED &&
      addon.getResourceURI(null).spec === root
    );
  }
  const saved = await AddonManager.getAddonByID(id);
  const addon = current(saved) ? saved : await install.install();
  const policy = WebExtensionPolicy.getByID(id);
  await policy?.readyPromise;
  const extension = WebExtensionPolicy.getByID(id)?.extension;
  if (
    !current(addon) ||
    !extension ||
    extension.rootURI.spec !== root ||
    (await IOUtils.computeHexDigest(path.path, "sha256")) !== sha256
  )
    throw new Error("uBlock Origin could not start.");
  const action =
    ExtensionParent.apiManager.global.browserActionFor(extension).action;
  // Gecko inherits the manifest icon from action.defaults. The pinned
  // uBO sets an own global icon to -loading, then sets the normal one only
  // after webRequest.start(). Both writes can precede this first poll.
  const icon = extension.getURL("img/icon_16.png");
  for (let i = 0; i < 900 && !closed; ++i) {
    const live = WebExtensionPolicy.getByID(id);
    if (!live?.active || live.extension !== extension || extension.hasShutdown)
      throw new Error("uBlock Origin stopped.");
    const global = action.getContextData(null);
    if (Object.hasOwn(global, "icon") && global.icon?.[16] === icon)
      return { extension, action };
    await pause(13);
  }
  throw new Error("uBlock Origin did not finish loading its filters.");
}

// Use the extension's own in-tab toolbar page. Its tab ID belongs to this
// ephemeral renderer. Extension addresses, titles and navigation never
// enter shared data or the local browsing history.
function controls(extension, action, view) {
  const page = gBrowser.getTabForBrowser(browser);
  const tabId = extension.tabManager.getWrapper(page).id;
  const { listenToPopup } = ChromeUtils.importESModule(
    "chrome://browser/content/MellowParent.sys.mjs",
  );
  const origin = extension.getURL("");
  let overlay = null;
  let creating = false;
  let panel = "Closed";
  let last = "";
  // Only these bundled resources need an embedded frame on a web page.
  // Gecko and uBO still check their own access rules and request tokens.
  function frame(spec) {
    if (!spec?.startsWith(origin)) return false;
    const path = spec.slice(origin.length).split(/[?#]/, 1)[0];
    return (
      path === "web_accessible_resources/epicker-ui.html" ||
      path === "web_accessible_resources/dom-inspector.html" ||
      path === "web_accessible_resources/click2load.html" ||
      path === "web_accessible_resources/noop.html"
    );
  }
  function report() {
    const icon = action.getIcon({ tabId })?.[16];
    const text = action.getPropertyFromDetails({ tabId }, "badgeText");
    const badge =
      typeof text === "string" && /^[\d kKM.>+,]{1,12}$/.test(text) ? text : "";
    const enabled = !icon?.endsWith("-off.png");
    const status = panel + enabled + badge;
    if (last !== status) {
      last = status;
      emit({ Protection: { enabled, badge, panel } });
    }
  }
  function close() {
    if (!overlay) return;
    const old = overlay;
    overlay = null;
    panel = "Closed";
    gBrowser.selectedTab = page;
    view.show(browser);
    if (old.isConnected && !old.closing)
      gBrowser.removeTab(old, { animate: false, skipPermitUnload: true });
    browser.focus();
  }
  const resources = new Map([
    ["Controls", "popup-fenix.html?tabId=" + tabId + "&intab=1"],
    ["Dashboard", "dashboard.html"],
    ["Logger", "logger-ui.html#_+" + tabId],
  ]);
  function show(kind) {
    if (kind === panel) return;
    if (kind !== "Closed" && !resources.has(kind)) return;
    close();
    if (kind !== "Closed") {
      const resource = resources.get(kind);
      creating = true;
      try {
        overlay = gBrowser.addTab(extension.getURL(resource), {
          triggeringPrincipal: extension.principal,
          skipAnimation: true,
          inBackground: false,
        });
      } finally {
        creating = false;
      }
      gBrowser.selectedTab = overlay;
      const target = overlay.linkedBrowser;
      if (kind === "Controls") {
        listenToPopup(target, (choice) => {
          if (
            panel !== "Controls" ||
            target !== overlay?.linkedBrowser ||
            target !== gBrowser.selectedBrowser ||
            target.currentURI?.spec !== extension.getURL(resource) ||
            target.contentPrincipal?.addonId !== extension.id
          )
            return;
          if (choice === "Dashboard" || choice === "Logger") show(choice);
        });
      }
      target.focus();
      view.show(target, origin);
      panel = kind;
    }
    report();
  }
  return {
    show,
    origin,
    frame,
    get logging() {
      return panel === "Logger";
    },
    get creating() {
      return creating;
    },
    check() {
      if (
        !WebExtensionPolicy.getByID(extension.id)?.active ||
        extension.hasShutdown
      ) {
        quit(new Error("uBlock Origin stopped."));
        return;
      }
      if (
        overlay &&
        (!overlay.isConnected ||
          overlay.closing ||
          gBrowser.selectedTab !== overlay)
      )
        close();
      report();
    },
  };
}
