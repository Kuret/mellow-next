"use strict";
(() => {
  if (window !== window.top) return;
  const notify = event => browser.runtime.sendNativeMessage("mellow_navigation", event).catch(() => {});
  const currentEntry = () => {
    try {
      const id = window.navigation?.currentEntry?.id;
      return typeof id === "string" && id ? id : null;
    } catch {
      return null;
    }
  };
  let edited = false;
  const mark = event => {
    if (!edited && event.isTrusted) {
      edited = true;
      notify("edited");
    }
  };
  window.addEventListener("input", mark, true);
  window.addEventListener("change", mark, true);
  const initial = currentEntry();
  let last = initial;
  const remember = id => {
    if (!id || id === last || edited) return;
    last = id;
    browser.runtime.sendMessage({type: "entry", entry: id}).catch(() => {});
  };
  browser.runtime.sendMessage({type: "method", entry: initial}).then(share => {
    if (share !== true) return;
    notify("get");
    window.addEventListener("pageshow", event => {
      if (event.isTrusted && event.persisted) notify("get");
    });
    const latest = currentEntry();
    if (latest && latest !== initial) remember(latest);
    try {
      window.navigation?.addEventListener?.("currententrychange", () => {
        remember(currentEntry());
      });
    } catch {}
  }).catch(() => {});
})();
