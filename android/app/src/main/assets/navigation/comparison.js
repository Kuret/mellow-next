"use strict";
// Only a pane of a linked comparison accepts this handshake.
// No listener on window, DOM messages, arbitrary eval or query from a page.
(() => {
  if (window !== window.top) return;
  let port;
  let asked = false;
  let generation = 0;
  const memory = { frames: true };
  // The app only knows these numbers. Each stands for one document in one
  // frame, as the browser named it. Another document gets another number.
  const frames = new Map();
  function numbered({ frameId, documentId }) {
    for (const [number, frame] of frames)
      if (frame.frameId === frameId && frame.documentId === documentId)
        return number;
    const number = frames.size + 1;
    frames.set(number, { frameId, documentId });
    return number;
  }
  function here(probe) {
    const reply = mellowTarget(document, probe, undefined, memory);
    const frame = reply?.frame && memory.frame;
    return {
      reply,
      frame: frame && {
        frameId: browser.runtime.getFrameId(frame),
        documentId: browser.runtime.getDocumentId(frame),
      },
    };
  }
  async function answer(probe) {
    const failed = { id: probe.id, result: { Err: "Page" } };
    const inner = probe.frame?.at(-1);
    let found;
    if (!inner) found = here(probe);
    else {
      const frame = frames.get(inner.id);
      if (!frame) return failed;
      found = await browser.runtime
        .sendMessage({ type: "compare-frame", probe, ...frame })
        .catch(() => null);
    }
    const reply = found?.reply;
    if (reply?.id !== probe.id) return failed;
    if (reply.frame) {
      if (!(found.frame?.frameId > 0) || !found.frame.documentId) return failed;
      reply.frame.id = numbered(found.frame);
    }
    return reply;
  }
  // A frame is about to show something else. Nothing that was meant for it
  // may go there any more.
  browser.runtime.onMessage.addListener((message) => {
    if (message?.type !== "compare-moved") return;
    for (const [number, frame] of frames)
      if (frame.frameId === message.frameId)
        port?.postMessage(JSON.stringify({ moved: number }));
  });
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
