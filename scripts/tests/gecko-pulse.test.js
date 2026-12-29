"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const source = fs.readFileSync(
  path.resolve(__dirname, "../../helpers/gecko/host.js"),
  "utf8",
);
const section = source.slice(
  source.indexOf("let pulsing;"),
  source.indexOf("function control(data)"),
);

function fixture(pid, reply = async () => true, attached = true) {
  const events = [];
  const context = {
    currentWindowGlobal: {
      documentURI: { spec: "https://example.test/" },
      getActor: () => ({ sendQuery: reply }),
      osPid: pid,
    },
  };
  const ask = vm.runInNewContext(section + "\npulse", {
    attached,
    browser: { browsingContext: context },
    web: () => true,
    emit: (event) => events.push(structuredClone(event)),
  });
  return { ask, events, context };
}

test("ordinary heartbeats carry no process details", async () => {
  const { ask, events } = fixture(8);
  await ask({ id: 5, document: true });
  await ask({ id: 6, document: false });
  await ask({ id: 7, document: true, renderer: true });
  assert.deepEqual(events, [
    { Pulse: 5 },
    { Pulse: 6 },
    { RendererProcess: 8 },
  ]);
});

test("only the current tab's privileged window can supply the renderer ID", async () => {
  const check = { id: 1, document: true, renderer: true };
  for (const sample of [
    fixture(0),
    fixture(-1),
    fixture(0x100000000),
    fixture(1.5),
    fixture(33, async () => ({ osPid: 8 })),
    fixture(44, async () => true, false),
  ]) {
    await sample.ask(check);
    assert.deepEqual(sample.events, []);
  }
  const changed = fixture(17, async () => {
    changed.context.currentWindowGlobal = { osPid: 18 };
    return true;
  });
  await changed.ask(check);
  assert.deepEqual(changed.events, []);
});
