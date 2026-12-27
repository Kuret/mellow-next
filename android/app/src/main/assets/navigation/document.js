"use strict";
(() => {
  if (window !== window.top) return;
  const notify = event => browser.runtime.sendNativeMessage("mellow_navigation", event).catch(() => {});
  let edited = false;
  const mark = event => {
    if (!edited && event.isTrusted) {
      edited = true;
      notify("edited");
    }
  };
  window.addEventListener("input", mark, true);
  window.addEventListener("change", mark, true);
  browser.runtime.sendMessage("method").then(share => {
    if (share !== true) return;
    notify("get");
    window.addEventListener("pageshow", event => {
      if (event.isTrusted && event.persisted) notify("get");
    });
  }).catch(() => {});
})();
