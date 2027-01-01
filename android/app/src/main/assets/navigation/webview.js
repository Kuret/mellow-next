// Injected only into a per-WebView isolated execution world.
(() => {
  "use strict";
  const top = window === window.top;
  if (!(top ? /^https?:/ : /^(?:https?|about):/).test(document.URL)) return;
  let active = false;
  mellowChecks.onmessage = ({ data }) => {
    if (!active) return;
    // Every frame gets a question about a frame. Only one of them answers.
    const reply = mellowTarget(document, JSON.parse(data));
    if (reply) mellowChecks.postMessage(JSON.stringify(reply));
  };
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
