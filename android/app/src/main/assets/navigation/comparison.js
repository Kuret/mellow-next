"use strict";
// Only Mellow's dedicated comparison session accepts this handshake.
// No listener on window, DOM messages, arbitrary eval or query from a page.
(() => {
  if (window !== window.top) return;
  let port;
  let generation = 0;
  async function connect() {
    const ticket = ++generation;
    try {
      const accepted = await browser.runtime.sendNativeMessage(
        "mellow_navigation",
        "linked-input",
      );
      if (accepted !== true || generation !== ticket || port) return;
      const link = browser.runtime.connectNative("mellow_navigation");
      port = link;
      link.onMessage.addListener((probe) => {
        if (link === port && generation === ticket)
          // A string preserves unsigned 32-bit checksums across GeckoBundle.
          link.postMessage(
            JSON.stringify(mellowTarget(document, JSON.parse(probe.json))),
          );
      });
      link.onDisconnect.addListener(() => {
        if (link === port) port = null;
      });
    } catch {
      // The native side treats a missing port as unavailable.
    }
  }
  window.addEventListener(
    "pageshow",
    (event) => {
      if (event.isTrusted && !port) connect();
    },
    true,
  );
  window.addEventListener(
    "pagehide",
    (event) => {
      if (!event.isTrusted) return;
      generation++;
      const old = port;
      port = null;
      old?.disconnect();
    },
    true,
  );
})();
