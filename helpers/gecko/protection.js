// The policy is part of our private runtime. Only this privileged built-in
// can bind the pipe. No path, script or request can come from web content.
async function installBlocker() {
  const { AddonManager } = ChromeUtils.importESModule(
    "resource://gre/modules/AddonManager.sys.mjs",
  );
  const { WebNavigationFrames } = ChromeUtils.importESModule(
    "resource://gre/modules/WebNavigationFrames.sys.mjs",
  );
  const id = "blocker@mellownext.app";
  const root = "resource:///mellow-blocker/";
  const prior = "uBlock0@raymondhill.net";
  const old = await AddonManager.getAddonByID(prior);
  if (old) await old.uninstall();
  if (WebExtensionPolicy.getByID(prior)?.active)
    throw Error("previous blocker");
  const { version } = await (await fetch(root + "manifest.json")).json();
  await AddonManager.maybeInstallBuiltinAddon(id, version, root);
  const addon = await AddonManager.getAddonByID(id);
  if (
    !addon?.isActive ||
    !addon.isBuiltin ||
    !addon.hidden ||
    !addon.isPrivileged ||
    addon.version !== version ||
    addon.getResourceURI(null).spec !== root
  )
    throw Error("built-in");
  await WebExtensionPolicy.getByID(id)?.readyPromise;
  const extension = WebExtensionPolicy.getByID(id)?.extension;
  const resolved = Services.io
    .getProtocolHandler("resource")
    .QueryInterface(Ci.nsISubstitutingProtocolHandler)
    .resolveURI(Services.io.newURI(root));
  if (!extension || extension.rootURI.spec !== resolved) throw Error("origin");
  for (let i = 0; i < 500 && !extension.mellow; ++i) await pause(10);
  const channel = extension.mellow;
  if (!channel) throw Error("background");
  const views = new Map();
  let generation;
  channel.disconnect = () => {
    if (!closed && !Services.startup.shuttingDown) unusable();
  };
  const measure = Services.prefs.getBoolPref(
    "browser.dom.window.dump.enabled",
    false,
  );
  channel.report = (tabId, data) => {
    if (measure && Number.isFinite(data.heldMs)) {
      dump("Mellow document ms " + data.heldMs + "\n");
      return;
    }
    views.get(tabId)?.receive(data);
  };
  return {
    async rules(update) {
      if (
        !Number.isSafeInteger(update.generation) ||
        update.generation < 0 ||
        !/^[0-9a-f]{64}$/.test(update.base)
      )
        throw Error("rules");
      const result = await channel.send({ ...update, type: "rules", measure });
      if (!result) throw Error("policy");
      generation = update.generation;
      if (measure) dump("Mellow policy " + JSON.stringify(result) + "\n");
      for (const view of views.values()) view.applied(generation);
    },
    bind(win, host, emit, filtering) {
      const tabId = extension.tabManager.getWrapper(
        win.gBrowser.getTabForBrowser(host),
      ).id;
      let committed = null,
        early = [];
      const view = {
        applied: (value) => emit({ RulesApplied: value }),
        receive({ event, documentId }) {
          if (event.Stopped) {
            if (web(event.Stopped.url)) emit(event);
            return;
          }
          if (!event.Filtering || !documentId) return;
          if (committed === documentId) emit(event);
          else if (
            documentId ===
            WebNavigationFrames.getDocumentId(host.browsingContext)
          ) {
            if (early.length >= 8) early.shift();
            early.push({ event, documentId });
          }
        },
      };
      views.set(tabId, view);
      win.addEventListener("unload", () => views.delete(tabId), { once: true });
      const ready = (async () => {
        if (
          typeof filtering === "boolean" &&
          !(await channel.send({ type: "switch", tabId, enabled: filtering }))
        )
          throw Error("switch");
        if (generation !== undefined) view.applied(generation);
      })();
      return {
        ready,
        committed() {
          committed = WebNavigationFrames.getDocumentId(host.browsingContext);
          for (const data of early.splice(0))
            if (data.documentId === committed) emit(data.event);
        },
        popup: (url, source) =>
          channel.send({ type: "popup", tabId, url, source }),
        openStopped: (url) => channel.send({ type: "openStopped", tabId, url }),
      };
    },
  };
}

function unusable(error) {
  if (closed) return;
  logFailure(error);
  closed = true;
  Services.startup.quit(Ci.nsIAppStartup.eForceQuit, 226);
}

// Preserve order across asynchronous policy updates, including when Rules,
// Prepare and Open arrive in a single socket read. Ordinary input stays sync.
function gated(blocker, control) {
  let ready = false,
    busy = false;
  const queue = [];
  function receive(data) {
    if (closed) return;
    if (data === "Shutdown" || data === "Close") return control(data);
    if (busy) {
      if (queue.length >= 1024) return unusable();
      queue.push(data);
    } else if (data.Rules) {
      busy = true;
      blocker
        .rules(data.Rules)
        .then(() => {
          ready = true;
          busy = false;
          while (queue.length && !busy && !closed) receive(queue.shift());
        })
        .catch(unusable);
    } else if (!ready && (data.Prepare !== undefined || data.Open || data.Web))
      unusable();
    else control(data);
  }
  return receive;
}
