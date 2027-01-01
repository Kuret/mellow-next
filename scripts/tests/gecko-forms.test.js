"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const source = name => fs.readFileSync(
  path.resolve(__dirname, "../../helpers/gecko", name), "utf8",
);
const host = source("host.js");
const reader = host.slice(host.indexOf("function listenForCommands("),
  host.indexOf("// Wait for both the extension"));
const watch = { Watch: { generation: 1, forms: true, submits: false } };
const field = { id: 2, role: "Username", min: null, max: null, patterned: false };
const origin = "https://login.example.test";
const doc = { generation: 1, top: 41, frame: 41, frame_id: 0, origin, top_origin: origin };
const target = { document: doc, revision: 1, id: 3, purpose: "Username", fields: [field] };
const prepare = { Prepare: { ticket: 1, target } };
const fill = { Fill: { ticket: 1, target, lengths: [["Username", 4]] } };

function packet(id, meta, body = "") {
  const bytes = Buffer.from(JSON.stringify(meta));
  const header = Buffer.alloc(12);
  header.write("MLF1");
  header.writeUInt32LE(id, 4);
  header.writeUInt32LE(bytes.length, 8);
  return Buffer.concat([header, bytes, Buffer.from(body)]);
}

function connection(manager, receive) {
  const socket = {};
  vm.runInNewContext(source("forms.js") + "\n" + reader + "\nlistenForCommands(receive)", {
    socket, manager, receive, closed: false, deferred: [],
    encode: new TextEncoder(), decode: new TextDecoder("utf-8", { fatal: true }),
    quit(error) { throw error; },
  });
  return bytes => socket.ondata({ data: Uint8Array.from(bytes).buffer });
}

test("MLF1 preserves profile routing, byte boundaries and ordinary commands", () => {
  for (const id of [0, 7]) {
    const seen = [];
    let owned;
    const write = connection(!!id, message => {
      if (id) assert.equal(message.Send.id, id);
      const command = id ? message.Send.command : message;
      if (!command.privateForms) return seen.push(command);
      command.privateForms((meta, bytes) => {
        if (meta.Fill) {
          owned = bytes;
          assert.equal(new TextDecoder().decode(bytes), "éML");
        }
        seen.push(structuredClone(meta));
      });
    });
    const close = id ? { Send: { id, command: "Close" } } : "Close";
    const bytes = Buffer.concat([packet(id, watch), packet(id, fill, "éML"),
      Buffer.from(JSON.stringify(close) + "\n")]);
    for (const byte of bytes) write([byte]);
    assert.deepEqual(seen, [watch, fill, "Close"]);
    assert.ok(owned.every(byte => byte === 0));
  }
});

test("bad lengths, wrong routes and malformed headers fail without echoing input", () => {
  for (const bytes of [
    packet(9, watch), packet(0, { Fill: { ...fill.Fill, lengths: [["Code", 4]] } }),
    packet(0, { Fill: { ...fill.Fill, lengths: [["Username", 4097]] } }),
    packet(0, { Watch: { ...watch.Watch, generation: 0 } }),
    packet(0, { Watch: watch.Watch, Fill: fill.Fill }),
    packet(0, { junk: "canary" }), packet(0, { junk: "x".repeat(32768) }),
  ]) {
    let calls = 0;
    assert.throws(() => connection(false, () => calls++)(bytes), /^Error: Invalid form transfer\.$/);
    assert.equal(calls, 0);
  }
});

test("a policy or startup queue cannot retain a fill body", () => {
  let deferred;
  connection(false, command => { deferred = command; })(packet(0, fill, "test"));
  deferred.privateForms((_, bytes) => assert.equal(bytes, null));
});
