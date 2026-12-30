"use strict";
// Report that a person edited an embedded form, never the field, value or URL.
// Only the top document talks to the app. A frame can't outlive that document,
// so its ID stays right even if this message arrives after a navigation.
(() => {
  if (window === window.top) return;
  let top;
  try {
    top = browser.runtime.getDocumentId(window.top);
  } catch {
    return;
  }
  const report = () => browser.runtime.sendMessage({type: "frame-edited", top}).catch(() => {});
  let edited = false;
  const mark = event => {
    if (!edited && event.isTrusted) {
      edited = true;
      report();
    }
  };
  // The top document can enter the cache before it hears about the edit.
  const repeat = event => {
    if (event.isTrusted && event.persisted && edited) report();
  };
  const listen = () => {
    window.addEventListener("input", mark, true);
    window.addEventListener("change", mark, true);
    window.addEventListener("pageshow", repeat);
  };
  listen();
  // Text editors often write their own frame. document.open() removes every
  // listener, but adding one that is still there changes nothing.
  new MutationObserver(listen).observe(document, {childList: true});
})();
