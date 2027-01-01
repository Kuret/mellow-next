import test from "node:test";
import assert from "node:assert/strict";
import { Filter } from "../extension/filter.mjs";
import { transfer } from "../extension/transfer.mjs";

const top = {
  tabId: 7,
  frameId: 0,
  requestId: "1",
  type: "main_frame",
  url: "https://site.test/a",
  method: "GET",
};
const script = {
  ...top,
  requestId: "2",
  type: "script",
  url: "https://ad.test/ad.js?private",
};

function fixture() {
  const events = [],
    registered = [],
    released = [];
  const filter = new Filter(
    (id, event) => events.push([id, event]),
    async (details, scripts) => scripts && registered.push(scripts),
  );
  const policy = (enabled = true, verdict = "Block") => ({
    active: () => enabled,
    check: (q) => (!enabled || q.kind === "Document" ? "Allow" : verdict),
    document: () => ({
      css: ".ad{}",
      main: "pinned",
      isolated: "",
      csp: "object-src 'none'",
    }),
    free: () => released.push(enabled),
  });
  return { events, registered, filter, policy, released };
}

test("no request escapes while waiting for rules, including a failed startup", async () => {
  for (const fail of [true, false]) {
    const { filter, policy } = fixture();
    let pending = true;
    const decision = filter.before(script).then((result) => {
      pending = false;
      return result;
    });
    await new Promise(setImmediate);
    assert.ok(pending);
    if (fail) filter.fail();
    else filter.install(policy(), 1);
    assert.deepEqual(await decision, { cancel: true });
  }
});

test("a navigation pins the old policy through its response and subrequests", async () => {
  const { filter, policy, registered, released } = fixture();
  filter.install(policy(), 1);
  await filter.before(top);
  filter.install(policy(false), 2);
  assert.deepEqual(released, []);
  const headers = await filter.headers({
    ...top,
    responseHeaders: [{ name: "X", value: "1" }],
  });
  assert.equal(headers.responseHeaders.at(-1).value, "object-src 'none'");
  assert.equal(registered[0].main, "pinned");
  assert.deepEqual(await filter.before(script), { cancel: true });
  const next = { ...top, requestId: "3" };
  await filter.before(next);
  await filter.headers(next);
  assert.deepEqual(await filter.before(script), {});
  assert.deepEqual(released, [true]);
  assert.equal(registered.length, 1);
});

test("a worker without a tab gets the strictest answer of the open views", () => {
  const { filter } = fixture();
  const worker = { ...script, tabId: -1, originUrl: "https://site.test/a" };
  const rewrite = { redirectUrl: "https://ad.test/ad.js" };
  const replace = { redirectUrl: "data:text/javascript;base64,AA==" };
  const seen = [];
  for (const [context, verdict] of [
    [1, "Allow"],
    [2, "Block"],
    [3, rewrite],
    [4, replace],
  ])
    filter.install(
      { free() {}, check: (q) => (seen.push(q), verdict) },
      1,
      context,
    );
  const answer = (...contexts) =>
    filter.detached(
      worker,
      contexts.map((context) => [context + 10, context]),
    );
  assert.deepEqual(answer(), { cancel: true });
  assert.deepEqual(answer(99), { cancel: true });
  assert.deepEqual(seen, []);
  assert.deepEqual(answer(1), {});
  assert.equal(seen[0].source, worker.originUrl);
  assert.equal(seen[0].top, worker.originUrl);
  assert.deepEqual(answer(1, 2, 4), { cancel: true });
  assert.deepEqual(answer(4, 2, 1), { cancel: true });
  assert.equal(answer(1, 3, 4), replace);
  assert.equal(answer(4, 3, 1), replace);
  // An open document keeps its own snapshot, also for its workers.
  filter.tab(11).policy = { check: () => "Block" };
  assert.deepEqual(answer(1), { cancel: true });
  filter.forget(1);
  assert.deepEqual(filter.detached(worker, [[31, 1]]), { cancel: true });
});

test("recent hits contain no paths and are bounded and throttled", async () => {
  const { filter, policy, events } = fixture();
  filter.install(policy(), 1);
  await filter.before(top);
  await filter.headers(top);
  filter.committed({ ...top, documentId: "first" });
  for (let i = 0; i < 200; i++)
    await filter.before({ ...script, url: "https://h" + i + ".test/private" });
  await new Promise((resolve) => setTimeout(resolve, 300));
  const updates = events.filter(([, event]) => event.Filtering);
  assert.ok(updates.length <= 2);
  const last = updates.at(-1)[1].Filtering;
  assert.equal(last.blocked, 200);
  assert.equal(last.recent.length, 20);
  assert.equal(last.recent[0].host, "h199.test");
  assert.ok(!JSON.stringify(last).includes("private"));
});

test("stop exceptions cover only a single top-level navigation", async () => {
  const { filter, policy, events } = fixture();
  filter.install({ ...policy(), check: () => "Stop" }, 1);
  assert.deepEqual(await filter.before(top), { cancel: true });
  assert.equal(events.at(-1)[1].Stopped.url, top.url);
  filter.openStopped(top.tabId, top.url);
  assert.deepEqual(await filter.before({ ...top, requestId: "2" }), {});
  assert.deepEqual(await filter.before({ ...top, requestId: "3" }), {
    cancel: true,
  });
});

test("only verified base bytes ever enter the mobile cache", async () => {
  const cache = new Map(),
    sent = [];
  const stream = transfer(cache, (m) => sent.push(m));
  const base =
    "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
  const promise = stream.read(base);
  await new Promise(setImmediate);
  assert.deepEqual(sent, [{ type: "need", base }]);
  stream.chunk({ base, index: 0, data: "YWJj", last: true });
  assert.equal(new TextDecoder().decode(await promise), "abc");
  assert.equal(cache.size, 1);
  assert.equal(new TextDecoder().decode(await stream.read(base)), "abc");
  assert.equal(sent.length, 1);
  cache.set(base, new Uint8Array([0]));
  const bad = stream.read(base);
  await new Promise((r) => setTimeout(r, 10));
  stream.chunk({ base, index: 1, data: "YWJj", last: true });
  await assert.rejects(bad);
});

test("rebinding a session affects only its next main document", async () => {
  const { filter, policy } = fixture();
  filter.install(policy(), 1, "work");
  filter.install(policy(false), 2, "personal");
  await filter.before(top, "work");
  await filter.headers(top, "personal");
  assert.deepEqual(await filter.before(script, "personal"), { cancel: true });
  const next = { ...top, requestId: "3" };
  await filter.before(next, "personal");
  await filter.headers(next, "personal");
  assert.deepEqual(await filter.before(script, "personal"), {});
  filter.forget("personal");
  assert.deepEqual(await filter.before(script, "personal"), { cancel: true });
});

test("shield events replace changed rows and reset on each committed address", async () => {
  const { filter, policy, events } = fixture();
  filter.install(policy(), 1);
  await filter.before(top);
  await filter.headers(top);
  await filter.before(script);
  filter.committed({ ...top, documentId: "one" });
  const first = events.at(-1)[1].Filtering;
  assert.equal(first.blocked, 1);
  assert.deepEqual(first.recent, [
    { kind: "Script", host: "ad.test", count: 1 },
  ]);
  await filter.before(script);
  await new Promise((resolve) => setTimeout(resolve, 300));
  assert.equal(events.at(-1)[1].Filtering.recent[0].count, 2);
  await filter.before(script);
  const next = { ...top, requestId: "next", url: "https://site.test/b" };
  await filter.before(next);
  await filter.headers(next);
  filter.committed({ ...next, documentId: "two" });
  await new Promise((resolve) => setTimeout(resolve, 300));
  assert.deepEqual(events.at(-1)[1].Filtering, {
    enabled: true,
    blocked: 0,
    recent: [],
  });
  filter.close(top.tabId);
});
