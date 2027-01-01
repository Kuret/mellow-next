import { test } from "node:test";
import assert from "node:assert/strict";
import { Exception } from "../extension/once.mjs";

const session = "a".repeat(32);
const url = "https://broken.test/login";
const tab = {
  tabId: 1,
  session,
  private: true,
  context: "new-private",
  blank: true,
};
const load = {
  tabId: 1,
  url,
  requestId: "1",
  type: "main_frame",
  method: "GET",
};
test("one explicit unfiltered page needs a fresh private session", () => {
  for (const entry of [
    { ...tab, private: false },
    { ...tab, blank: false },
    { ...tab, context: "" },
    { ...tab, session: "wrong" },
  ]) {
    const once = new Exception(() => {});
    assert.equal(once.allow(entry, session, url), false);
  }
  const events = [];
  const once = new Exception((e) => events.push(e));
  assert.equal(once.allow(tab, session, url), true);
  assert.equal(once.allow(tab, session, url), false);
  assert.equal(
    once.allow(
      { ...tab, tabId: 2, session: "b".repeat(32) },
      "b".repeat(32),
      url,
    ),
    false,
  );
  assert.equal(once.request(load), true);
  assert.equal(
    once.request({ ...load, type: "script", url: "https://cdn.test/js" }),
    true,
  );
  once.commit({ ...load, frameId: 0, documentId: "doc" });
  assert.equal(once.request({ ...load, requestId: "2" }), false);
  assert.equal(once.request({ ...load, type: "script" }), false);
  assert.equal(events.at(-1).unfiltered, true);
  once.closed(session);
  assert.equal(once.request(load), undefined);
});
test("redirects, mismatched initial requests and history restores end the exception", () => {
  for (const move of ["redirect", "mistyped", "restore", "popup"]) {
    const once = new Exception(() => {});
    once.allow(tab, session, url);
    if (move !== "mistyped") once.request(load);
    if (move === "restore") {
      once.commit({ ...load, frameId: 0, documentId: "1" });
      once.commit({ ...load, frameId: 0, documentId: "2" });
    } else if (move === "popup") once.end(1);
    else
      assert.equal(
        once.request({ ...load, url: "https://other.test/" }),
        false,
      );
    assert.equal(once.request({ ...load, type: "image" }), false);
  }
});
