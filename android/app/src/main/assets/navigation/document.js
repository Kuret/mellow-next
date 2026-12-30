"use strict";
(() => {
  if (window !== window.top) return;
  const notify = event => browser.runtime.sendNativeMessage("mellow_navigation", event).catch(() => {});
  // An edit can overtake its address on the way to the app. The app answers
  // true at the next address. Gecko drops replies to a departed document, so
  // only a live one can repeat its edit.
  const reportEdit = () => notify("edited").then(again => {
    if (again === true) reportEdit();
  });
  const currentEntry = () => {
    try {
      const id = window.navigation?.currentEntry?.id;
      return typeof id === "string" && id ? id : null;
    } catch {
      return null;
    }
  };
  let edited = false;
  let shared = false;
  const markEdited = () => {
    if (edited) return;
    edited = true;
    reportEdit();
  };
  const mark = event => {
    if (event.isTrusted) markEdited();
  };
  window.addEventListener("input", mark, true);
  window.addEventListener("change", mark, true);
  // Our background script relays edits from this document's embedded frames.
  browser.runtime.onMessage.addListener((message, sender) => {
    if (sender.id === browser.runtime.id && message === "frame-edited") markEdited();
  });
  // A cached document returns with its fields, but the app sees a new visit.
  window.addEventListener("pageshow", event => {
    if (!event.isTrusted || !event.persisted) return;
    if (shared) notify("get");
    if (edited) reportEdit();
  });
  const initial = currentEntry();
  let last = initial;
  const remember = id => {
    if (!id || id === last || edited) return;
    last = id;
    browser.runtime.sendMessage({type: "entry", entry: id}).catch(() => {});
  };
  browser.runtime.sendMessage({type: "method", entry: initial}).then(share => {
    if (share !== true) return;
    shared = true;
    notify("get");
    const latest = currentEntry();
    if (latest && latest !== initial) remember(latest);
    try {
      window.navigation?.addEventListener?.("currententrychange", () => {
        remember(currentEntry());
      });
    } catch {}
  }).catch(() => {});
})();
