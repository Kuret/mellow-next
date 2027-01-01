import test from "node:test";
import assert from "node:assert/strict";
import { Documents } from "../extension/documents.mjs";

test("the same URL in another Space waits even when the first tab is switched off", async (t) => {
  const scripts = new Set();
  globalThis.browser = {
    contentScripts: {
      async register(options) {
        scripts.add(options);
        return { unregister: async () => scripts.delete(options) };
      },
    },
  };
  t.after(() => delete globalThis.browser);
  const tabs = new Documents();
  const first = {
    tabId: 1,
    frameId: 0,
    requestId: "1",
    type: "main_frame",
    url: "https://example.test/a?b=1",
  };
  const next = {
    ...first,
    tabId: 2,
    requestId: "2",
    url: first.url + "#section",
  };
  await tabs.register(first, null);
  const pending = tabs.register(next, {
    main: "scriptlet()",
    css: ".ad{display:none}",
  });
  await tabs.finish({ ...first, tabId: next.tabId });
  assert.equal(scripts.size, 1);
  assert.equal([...scripts][0].css.length, 0);
  await tabs.finish(first);
  await pending;
  assert.equal(scripts.size, 2);
  assert.deepEqual(
    [...scripts].map((s) => s.world),
    ["MAIN", "ISOLATED"],
  );
  assert.equal([...scripts][1].cssOrigin, "user");
  await tabs.finish(next);
  assert.equal(scripts.size, 0);
  assert.equal(tabs.waiting.size, 0);
});
