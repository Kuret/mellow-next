// Injected only into a per-WebView isolated execution world.
(() => {
  "use strict";
  if (window !== window.top || !/^https?:/.test(document.URL)) return;
  let active = false;
  mellowChecks.onmessage = ({ data }) => {
    if (active)
      mellowChecks.postMessage(
        JSON.stringify(mellowTarget(document, JSON.parse(data))),
      );
  };
  window.addEventListener(
    "pageshow",
    ({ isTrusted }) => {
      if (!isTrusted) return;
      active = true;
      mellowChecks.postMessage("ready");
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
})();
