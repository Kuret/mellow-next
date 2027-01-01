"use strict";

const assert = require("node:assert/strict");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const source = fs.readFileSync(
  path.resolve(__dirname, "../../helpers/gecko/profile.js"),
  "utf8",
);

// With `slow`, the empty document of a window only ends when the test says so.
function spares({ slow = false } = {}) {
  const timers = [];
  const opened = [];
  const observers = new Set();
  const focus = { activeWindow: null };
  const wp = { STATE_STOP: 16, STATE_IS_NETWORK: 262144 };
  let now = 10000;
  const spare = vm.runInNewContext(source + "\nspareWindow()", {
    ChromeUtils: {
      importESModule: () => ({
        BrowserWindowTracker: {
          // Older Gecko helpers awaited startup alone.
          promiseOpenWindow() {
            const child = this.openWindow();
            return new Promise((resolve) => {
              observers.add(() => resolve(child));
            });
          },
          openWindow() {
            const listeners = new Set();
            const progress = new Set();
            const child = {
              closed: false,
              close() {
                this.closed = true;
              },
              addEventListener: (_, fn) => setImmediate(fn),
              progress,
              // What the content process reports of a document in the window.
              ends(isTopLevel = true, flags = wp.STATE_STOP | wp.STATE_IS_NETWORK) {
                for (const listener of [...progress])
                  listener.onStateChange({}, { isTopLevel }, null, flags);
              },
              gBrowser: {
                addTabsProgressListener: (listener) => progress.add(listener),
                removeTabsProgressListener: (listener) => progress.delete(listener),
                tabs: [{}],
                currentURI: { spec: "about:blank" },
                tabContainer: {
                  addEventListener: (_, fn) => listeners.add(fn),
                  removeEventListener: (_, fn) => listeners.delete(fn),
                },
              },
              listeners,
            };
            child.focus = () => (focus.activeWindow = child);
            child.focus();
            opened.push(child);
            // Its browser comes first, then its startup and its document.
            setImmediate(() =>
              setImmediate(() => {
                for (const done of [...observers]) done(child);
                if (!slow) child.ends();
              }),
            );
            return child;
          },
        },
      }),
    },
    Cc: { "@mozilla.org/supports-string;1": { createInstance: () => ({}) } },
    Ci: { nsIWebProgressListener: wp },
    Services: {
      focus,
      tm: { dispatchToMainThread: (fn) => fn() },
      obs: {
        addObserver: (fn) => observers.add(fn),
        removeObserver: (fn) => observers.delete(fn),
      },
    },
    window: {},
    closed: false,
    Date: { now: () => now },
    logFailure: assert.fail,
    queueMicrotask,
    setTimeout: (fn) => timers.push(fn),
    clearTimeout() {},
  });
  const settle = async () => {
    for (let i = 0; i < 4; i++) await new Promise(setImmediate);
  };
  return {
    spare,
    opened,
    focus,
    settle,
    async tick(ms) {
      now += ms;
      timers.splice(0).forEach((fn) => fn());
      await settle();
    },
  };
}

module.exports = { source, spares };
