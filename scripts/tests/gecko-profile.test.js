"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const source = fs.readFileSync(
  path.resolve(__dirname, "../../helpers/gecko/profile.js"),
  "utf8",
);

function controller(textureHandshake) {
  const replies = [];
  let launches = 0;
  const receive = vm.runInNewContext(source + "\nprofileController()", {
    ChromeUtils: {
      importESModule: () => ({
        BrowserWindowTracker: {
          promiseOpenWindow() {
            launches++;
            return new Promise(() => {});
          },
        },
      }),
    },
    Services: { prefs: { setBoolPref() {} } },
    socket: { send: (bytes) => replies.push(Buffer.from(bytes)) },
    textureHandshake,
    guardTabs() {},
    web: () => true,
    Cc: { "@mozilla.org/supports-string;1": { createInstance: () => ({}) } },
    Ci: {},
    window: {},
    quit: assert.fail,
  });
  return { receive, replies, launches: () => launches };
}

test("a profile can report readiness without opening a page", () => {
  for (const textures of [false, true]) {
    const { receive, replies, launches } = controller(textures);
    if (textures) {
      assert.throws(() => receive({ Prepare: 1 }), /negotiation/);
      receive({ SharedTextures: false });
    }
    for (const id of [1, 0x12345678, 0xffffffff]) {
      receive({ Prepare: id });
      const packet = replies.shift();
      assert.equal(packet.length, 8);
      assert.equal(packet.readUInt32LE(0), id);
      assert.equal(packet.toString("ascii", 4), "MLP1");
      assert.equal(launches(), 0);
    }
    for (const id of [-3, 0, 3.5, 0x100000000, "4", null]) {
      assert.throws(() => receive({ Prepare: id }), /Invalid page ID/);
    }
    assert.equal(replies.length, 0);
    assert.equal(launches(), 0);
    receive({ Open: { id: 2, size: {}, url: "https://example.test", shield: true } });
    assert.equal(launches(), 1);
    assert.throws(() => receive({ Prepare: 2 }), /Invalid page ID/);
  }
});
