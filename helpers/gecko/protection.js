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
  const generations = new Map(),
    retired = new Set();
  const valid = (key) => Number.isInteger(key) && key > 0 && key <= 0xffffffff;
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
    installed: (space) => generations.has(space),
    async drop(space, retire) {
      if (!valid(space)) throw Error("space");
      if (retire) retired.add(space);
      generations.delete(space);
      await channel.send({ type: "forget", space });
    },
    async rules(update, space) {
      // MAX_SPACE_KEYS plus the unkeyed startup policy.
      if (
        space !== undefined &&
        (!valid(space) ||
          retired.has(space) ||
          (!generations.has(space) && generations.size >= 257))
      )
        throw Error("space");
      if (
        !Number.isSafeInteger(update.generation) ||
        update.generation < 0 ||
        !/^[0-9a-f]{64}$/.test(update.base)
      )
        throw Error("rules");
      if (generations.get(space) >= update.generation) return;
      const result = await channel.send({
        ...update,
        type: "rules",
        measure,
        space,
      });
      if (!result) throw Error("policy");
      if (result.failure !== undefined) {
        let detail = result.failure;
        if (measure) {
          const library = "MELLOW_BLOCKING_LIBRARY";
          const directory = "MELLOW_BLOCKING_DIR";
          if (detail.startsWith(library) || detail === "library")
            detail += " " + JSON.stringify(Services.env.get(library));
          if (detail.startsWith(directory) || detail === "base") {
            const separator = Services.appinfo.OS === "WINNT" ? "\\" : "/";
            const file =
              Services.env.get(directory) + separator + update.base + ".rules";
            detail += " " + JSON.stringify(file);
          }
        }
        throw Error(detail);
      }
      generations.set(space, update.generation);
      if (measure) dump("Mellow policy " + JSON.stringify(result) + "\n");
      for (const view of views.values())
        if (view.space === space) view.applied(update.generation);
    },
    bind(win, host, emit, filtering, space) {
      const tabId = extension.tabManager.getWrapper(
        win.gBrowser.getTabForBrowser(host),
      ).id;
      let committed = null,
        early = [];
      let acknowledged;
      const view = {
        space,
        applied(value) {
          if (value === undefined || value === acknowledged) return;
          acknowledged = value;
          emit({ RulesApplied: value });
        },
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
        if (space !== undefined) {
          if (
            !generations.has(space) ||
            !(await channel.send({ type: "bind", space, tabId }))
          )
            throw Error("space");
        } else if (
          typeof filtering === "boolean" &&
          !(await channel.send({ type: "switch", tabId, enabled: filtering }))
        )
          throw Error("switch");
        view.applied(generations.get(space));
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
  async function apply(data) {
    if (data.Rules) {
      await blocker.rules(data.Rules);
      ready = true;
      return;
    }
    if (!ready) throw Error("rules");
    if (data.DropSpace !== undefined) {
      control(data);
      return blocker.drop(data.DropSpace, true);
    }
    const { space, update } = data.RulesFor;
    if (space === undefined) throw Error("space");
    try {
      await blocker.rules(update, space);
    } catch (error) {
      logFailure(error);
      control({ DropSpace: space, failed: true });
      await blocker.drop(space, false);
    }
  }
  function receive(data) {
    if (closed) return;
    if (data === "Shutdown" || data === "Close") return control(data);
    if (busy) {
      if (queue.length >= 1024) return unusable();
      queue.push(data);
    } else if (data.Rules || data.RulesFor || data.DropSpace !== undefined) {
      busy = true;
      apply(data)
        .then(() => {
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
