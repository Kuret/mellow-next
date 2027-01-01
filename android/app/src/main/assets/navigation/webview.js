// Injected only into a per-WebView isolated execution world.
(() => {
  "use strict";
  const top = window === window.top;
  if (!(top ? /^https?:/ : /^(?:https?|about):/).test(document.URL)) return;
  let active = false;
  const memory = { frames: true };
  const GREETING = "mellow:";
  mellowChecks.onmessage = ({ data }) => {
    if (!active) return;
    // Each frame has a line of its own to the app. Only this one was asked.
    const reply = mellowTarget(document, JSON.parse(data), undefined, memory);
    if (!reply) return;
    if (reply.frame) {
      // The app can't tell which line belongs to this element. Pass a word
      // through it. Only the document inside can hand that to the app.
      reply.hello = Array.from(crypto.getRandomValues(new Uint32Array(4)), (n) =>
        n.toString(16),
      ).join("-");
      memory.frame.contentWindow?.postMessage(GREETING + reply.hello, "*");
    }
    mellowChecks.postMessage(JSON.stringify(reply));
  };
  // First in line, so the page itself never hears the word.
  if (!top)
    window.addEventListener(
      "message",
      (event) => {
        if (
          !event.isTrusted ||
          event.source !== window.parent ||
          typeof event.data !== "string" ||
          !event.data.startsWith(GREETING)
        )
          return;
        event.stopImmediatePropagation();
        mellowChecks.postMessage(
          JSON.stringify({ hello: event.data.slice(GREETING.length) }),
        );
      },
      true,
    );
  function connect() {
    if (active) return;
    active = true;
    mellowChecks.postMessage(top ? "ready" : "frame");
  }
  window.addEventListener(
    "pageshow",
    ({ isTrusted }) => {
      if (isTrusted) connect();
    },
    true,
  );
  window.addEventListener(
    "pagehide",
    ({ isTrusted }) => {
      if (!isTrusted) return;
      active = false;
      mellowChecks.postMessage("gone");
    },
    true,
  );
  // A cookie dialog can be up long before the last image has loaded.
  connect();
})();
