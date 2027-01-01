"use strict";
// Only a pane of a linked comparison accepts this handshake.
// No listener on window, DOM messages, arbitrary eval or query from a page.
(() => {
  if (window !== window.top) return;
  let port;
  let asked = false;
  let generation = 0;
  async function answer(probe) {
    if (!probe.frame?.length) return mellowTarget(document, probe);
    const reply = await browser.runtime
      .sendMessage({ type: "compare-frames", probe })
      .catch(() => null);
    return reply ?? { id: probe.id, result: { Err: "Page" } };
  }
  async function connect() {
    if (asked) return;
    asked = true;
    const ticket = ++generation;
    try {
      const accepted = await browser.runtime.sendNativeMessage(
        "mellow_navigation",
        "linked-input",
      );
      if (accepted !== true || generation !== ticket || port) return;
      const link = browser.runtime.connectNative("mellow_navigation");
      port = link;
      link.onMessage.addListener(async (probe) => {
        if (link !== port || generation !== ticket) return;
        const reply = await answer(JSON.parse(probe.json));
        // A string preserves unsigned 32-bit checksums across GeckoBundle.
        if (link === port && generation === ticket)
          link.postMessage(JSON.stringify(reply));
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
      if (event.isTrusted) connect();
    },
    true,
  );
  window.addEventListener(
    "pagehide",
    (event) => {
      if (!event.isTrusted) return;
      asked = false;
      generation++;
      const old = port;
      port = null;
      old?.disconnect();
    },
    true,
  );
  // A cookie dialog can be up long before the last image has loaded.
  connect();
})();
