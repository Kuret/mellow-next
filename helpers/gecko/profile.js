// Building a browser window takes longer than loading most pages. Keep one
// blank window ready for the next tab. It has no route and no address, and
// it is used once. Nothing from a closed tab ever returns to it.
function spareWindow() {
  const { BrowserWindowTracker } = ChromeUtils.importESModule(
    "resource:///modules/BrowserWindowTracker.sys.mjs",
  );
  let spare = null;
  let timer = 0;
  let touched = 0;
  // The window starts with an empty document in a content process that may
  // still be starting. A page gets a process of its own. If that one is ready
  // first, Gecko hears of the empty document last and takes it for the page: the
  // page then has no address or never paints. So let the empty one finish.
  function emptied(child) {
    const wp = Ci.nsIWebProgressListener;
    return new Promise((resolve) => {
      const attach = () => {
        const { gBrowser } = child;
        const listener = {
          onStateChange(_browser, progress, _request, flags) {
            if (
              progress?.isTopLevel &&
              flags & wp.STATE_STOP &&
              flags & wp.STATE_IS_NETWORK
            )
              done();
          },
        };
        const done = () => {
          clearTimeout(limit);
          if (!child.closed) gBrowser.removeTabsProgressListener(listener);
          resolve();
        };
        const limit = setTimeout(done, 8000);
        gBrowser.addTabsProgressListener(listener);
      };
      // The window makes its browser in this same event. Listen from then on,
      // so that no report can come too early.
      child.addEventListener(
        "DOMContentLoaded",
        () => Services.tm.dispatchToMainThread(attach),
        { once: true },
      );
    });
  }
  function started(child) {
    const topic = "browser-delayed-startup-finished";
    return new Promise((resolve) => {
      const done = (subject) => {
        if (subject !== child) return;
        Services.obs.removeObserver(done, topic);
        resolve();
      };
      Services.obs.addObserver(done, topic);
    });
  }
  async function open({ width, height }, used = null) {
    const args = Cc["@mozilla.org/supports-string;1"].createInstance(
      Ci.nsISupportsString,
    );
    args.data = "about:blank";
    const child = BrowserWindowTracker.openWindow({
      args,
      openerWindow: window,
      features: `width=${width},height=${height},suppressanimation`,
    });
    const empty = emptied(child);
    await started(child);
    // Without a window manager, a new window takes the keyboard at once.
    // Give it back to the page in use, or typing there goes nowhere.
    if (used && !used.closed && Services.focus.activeWindow === child)
      used.focus();
    await empty;
    return child;
  }
  // An extension may pick this window for a tab of its own. Close that tab
  // at once, as the coordinator does, until a page takes the window over.
  function refuse({ target }) {
    target.linkedBrowser?.stop();
    queueMicrotask(() => {
      if (target.isConnected)
        target.ownerGlobal.gBrowser.removeTab(target, {
          animate: false,
          skipPermitUnload: true,
        });
    });
  }
  function untouched(child) {
    const { tabs, currentURI } = child.gBrowser;
    return tabs.length === 1 && currentURI.spec === "about:blank";
  }
  function prepare(size) {
    if (spare) return;
    spare = open(size, Services.focus.activeWindow)
      .then((child) => {
        child.gBrowser.tabContainer.addEventListener("TabOpen", refuse);
        return child;
      })
      .catch((error) => {
        logFailure(error);
        spare = null;
      });
  }
  function later(size) {
    clearTimeout(timer);
    timer = setTimeout(() => {
      if (closed || spare) return;
      // This blocks every page of the profile for a moment. Wait until
      // nobody is scrolling or typing.
      if (Date.now() - touched < 900) later(size);
      else prepare(size);
    }, 1000);
  }
  return {
    prepare,
    touch() {
      touched = Date.now();
    },
    async take(size) {
      const ready = spare;
      spare = null;
      later(size);
      if (!ready) return open(size);
      const child = await ready;
      if (!child || child.closed) return open(size);
      child.gBrowser.tabContainer.removeEventListener("TabOpen", refuse);
      if (untouched(child)) return child;
      child.close();
      return open(size);
    },
  };
}

// A single built-in extension and browser profile back a set of independent
// privileged windows. Only browser chrome can bind a window to a local
// route. A page URL, tab title or window name never selects a route.
function profileController(blocker, owners, transfers, media, spare) {
  const { bindView } = ChromeUtils.importESModule(
    "chrome://browser/content/MellowParent.sys.mjs",
  );
  Services.prefs.setBoolPref("browser.zoom.siteSpecific", false);
  const slots = new Map();
  let negotiate = textureHandshake;
  let textures = null;
  let last = 0;
  let queued = 0;
  function notice(id) {
    if (closed || socket.readyState !== "open") return;
    const packet = new DataView(new ArrayBuffer(8));
    packet.setUint32(4, id, true);
    socket.send(packet.buffer);
  }
  function finish(slot) {
    if (!slots.delete(slot.id)) return;
    queued -= slot.queue.length;
    slot.queue = [];
    const capture = owners.get(slot.browser)?.media;
    if (slot.browser) owners.delete(slot.browser);
    // A grant can outlive the window while its content process unloads.
    if (!capture?.close(() => notice(slot.id))) notice(slot.id);
    const child = slot.child;
    if (child && !child.closed) child.close();
  }
  function deliver(slot, data) {
    if (slot.started) {
      slot.receive(data);
    } else {
      const current = slot.queue.at(-1);
      if (
        (current?.Input?.Motion && data.Input?.Motion) ||
        (current?.Input?.Resize && data.Input?.Resize) ||
        (current?.Pulse && data.Pulse)
      ) {
        slot.queue[slot.queue.length - 1] = data;
      } else if (slot.queue.length >= 256 || queued >= 1024) {
        finish(slot);
      } else {
        slot.queue.push(data);
        queued++;
      }
    }
  }
  // A refused key may have no browser yet. Send the routed MLE1 failure
  // before the close notice without starting a document for this slot.
  function refuseRules({ id, url }) {
    const bytes = encode.encode(
      JSON.stringify({ Failure: { url, code: 226 } }),
    );
    const packet = new DataView(new ArrayBuffer(12 + bytes.length));
    packet.setUint32(0, id, true);
    packet.setUint32(4, 0x4d4c4531);
    packet.setUint32(8, bytes.length, true);
    new Uint8Array(packet.buffer).set(bytes, 12);
    socket.send(packet.buffer);
  }
  async function launch({ id, size, url, filtering, linked, space }) {
    if (!Number.isInteger(id) || id <= last || id > 0xffffffff)
      throw new Error("Invalid page ID.");
    last = id;
    if (!web(url) || slots.size >= 32) {
      notice(id);
      return;
    }
    if (space !== undefined && !blocker.installed(space)) {
      refuseRules({ id, url });
      notice(id);
      return;
    }
    const slot = { id, url, space, queue: [] };
    slots.set(id, slot);
    try {
      const child = await spare.take(size);
      if (closed || !slots.has(id)) {
        child.close();
        return;
      }
      slot.child = child;
      if (nativeWayland) {
        // Set the native GTK title while the window still holds about:blank.
        // Never use a document title or the order in which GTK maps windows.
        if (!/^[a-zA-Z0-9]{48}$/.test(windowKey))
          throw new Error("Missing window identifier.");
        const appWindow = child.docShell.treeOwner
          .QueryInterface(Ci.nsIInterfaceRequestor)
          .getInterface(Ci.nsIAppWindow);
        const title = appWindow.title;
        appWindow.title = windowKey + "-" + id;
        appWindow.title = title;
      }
      child.addEventListener("unload", () => finish(slot), { once: true });
      bindView(child, {
        socket,
        id,
        nativeWayland,
        textures,
        inspectable: inspectable && linked !== true,
        comparable: linked === true,
        blocker,
        filtering,
        space,
        owners,
        transfers,
        media,
        ready(browser, receive) {
          slot.browser = browser;
          slot.receive = receive;
        },
        quit: () => finish(slot),
        live: () => slots.has(id),
        crowded: () =>
          [...slots.values()].filter((slot) => slot.receive && !slot.hidden)
            .length > 1,
      });
      Services.scriptloader.loadSubScript(
        "chrome://browser/content/mellow-host.js",
        child,
      );
      if (!slot.receive) throw new Error("Browser surface did not start.");
      try {
        await slot.receive.ready;
      } catch (error) {
        if (slots.has(id)) refuseRules(slot);
        throw error;
      }
      if (!slots.has(id)) return;
      slot.receive({ Input: { Resize: size } });
      slot.receive({ Web: { Load: url } });
      slot.started = true;
      queued -= slot.queue.length;
      for (const data of slot.queue.splice(0)) {
        if (!slots.has(id)) break;
        slot.receive(data);
      }
    } catch (error) {
      logFailure(error);
      finish(slot);
    }
  }
  // The coordinator stays on its initial blank page. It never navigates.
  guardTabs();
  return (data) => {
    if (data === "Shutdown") quit();
    else if (negotiate) {
      if (typeof data.SharedTextures !== "boolean")
        throw new Error("Missing texture negotiation.");
      negotiate = false;
      if (data.SharedTextures) textures = textureOffers(window.windowUtils);
    } else if (textures && data.Received !== undefined) {
      textures.received(data.Received);
    } else if (data.Prepare !== undefined) {
      const id = data.Prepare;
      if (!Number.isInteger(id) || id <= last || id > 0xffffffff)
        throw new Error("Invalid page ID.");
      const packet = new DataView(new ArrayBuffer(8));
      packet.setUint32(0, id, true);
      packet.setUint32(4, 0x4d4c5031); // MLP1
      socket.send(packet.buffer);
    } else if (data.DropSpace !== undefined) {
      for (const slot of slots.values()) {
        if (slot.space !== data.DropSpace) continue;
        if (data.failed) refuseRules(slot);
        finish(slot);
      }
    } else if (data.Open) launch(data.Open).catch(quit);
    else if (data.Send) {
      const { id, command } = data.Send;
      const slot = slots.get(id);
      if (!slot) return;
      if (command.Input || command.Web) spare.touch();
      if (typeof command.Freeze === "boolean") slot.hidden = command.Freeze;
      if (command === "Close") finish(slot);
      else {
        if (command.Pulse) notice(0);
        try {
          deliver(slot, command);
        } catch (error) {
          logFailure(error);
          finish(slot);
        }
      }
    } else throw new Error("Unrecognized page command.");
  };
}
