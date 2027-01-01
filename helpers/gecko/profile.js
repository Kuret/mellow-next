// A single signed extension and browser profile back a set of independent
// privileged windows. Only browser chrome can bind a window to a local
// route. A page URL, tab title or window name never selects a route.
function profileController(blocker, owners, transfers, media) {
  const { bindView } = ChromeUtils.importESModule(
    "chrome://browser/content/MellowParent.sys.mjs",
  );
  const { BrowserWindowTracker } = ChromeUtils.importESModule(
    "resource:///modules/BrowserWindowTracker.sys.mjs",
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
    if (slot.receive) {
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
  async function launch({ id, size, url, shield, linked }) {
    if (!Number.isInteger(id) || id <= last || id > 0xffffffff)
      throw new Error("Invalid page ID.");
    last = id;
    if (!shield || !web(url) || slots.size >= 32) {
      notice(id);
      return;
    }
    const slot = { id, queue: [] };
    slots.set(id, slot);
    const args = Cc["@mozilla.org/supports-string;1"].createInstance(
      Ci.nsISupportsString,
    );
    args.data = "about:blank";
    try {
      const child = await BrowserWindowTracker.promiseOpenWindow({
        args,
        openerWindow: window,
        features: `width=${size.width},height=${size.height},suppressanimation`,
      });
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
        owners,
        transfers,
        media,
        ready(browser, receive) {
          slot.browser = browser;
          slot.receive = receive;
        },
        quit: () => finish(slot),
        live: () => slots.has(id),
      });
      Services.scriptloader.loadSubScript(
        "chrome://browser/content/mellow-host.js",
        child,
      );
      if (!slot.receive) throw new Error("Browser surface did not start.");
      slot.receive({ Input: { Resize: size } });
      slot.receive({ Web: { Load: url } });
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
  guardTabs({ creating: false });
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
    } else if (data.Open) launch(data.Open).catch(quit);
    else if (data.Send) {
      const { id, command } = data.Send;
      const slot = slots.get(id);
      if (!slot) return;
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
