"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");
const source = fs.readFileSync(
  path.resolve(__dirname, "../../helpers/gecko/compositor.js"),
  "utf8",
);

function setup({ badSize, unavailable } = {}) {
  const calls = [];
  const sent = [];
  const sizes = [];
  const cache = [0x12, 0x34, 0xab, 255];
  let fresh = true;
  let shown;
  const make = vm.runInNewContext(source + "\ncompositorFrames", {
    Ci: {},
    window: {
      devicePixelRatio: 1.5,
      windowUtils: {
        takeMellowFrame: unavailable
          ? null
          : (width, height, repeat) => {
              calls.push([width, height, repeat]);
              if (badSize) return new ArrayBuffer(7);
              if (!repeat && !fresh) return null;
              fresh = false;
              return Uint8Array.from(cache).buffer;
            },
      },
      docShell: {
        treeOwner: {
          QueryInterface: () => ({ setSize: (...args) => sizes.push(args) }),
        },
      },
    },
    ImageData: class {
      constructor(data, width, height) {
        this.data = data;
        this.width = width;
        this.height = height;
      }
    },
    transmit(header, frame) {
      sent.push([[...new Uint8Array(header)], [...new Uint8Array(frame)]]);
    },
  });
  const canvas = {};
  const ctx = {
    putImageData(image) {
      shown = image;
    },
    getImageData() {
      return shown;
    },
  };
  const menu = {
    visible: false,
    paint(context, scale) {
      assert.equal(context, ctx);
      assert.equal(scale, 1.5);
      assert.deepEqual([...shown.data], [0xab, 0x34, 0x12, 255]);
      shown.data.set([0x45, 0x67, 0x89, 255]);
    },
  };
  const frames = make(menu, canvas, ctx);
  return {
    calls,
    sizes,
    sent,
    canvas,
    menu,
    frames,
    draw: (invalid = false) => frames.draw(1, 1, 1, invalid),
  };
}

test("a completed WebRender frame goes straight to the wire once", () => {
  const s = setup();
  s.frames.resize(721, 461, 1.25);
  assert.deepEqual(s.sizes, [[901, 576, true]]);
  assert.ok(s.draw());
  assert.equal(s.draw(true), false);
  assert.deepEqual(s.sent, [
    [
      [77, 76, 87, 49, 1, 0, 0, 0, 1, 0, 0, 0],
      [0x12, 0x34, 0xab, 255],
    ],
  ]);
  assert.deepEqual(s.canvas, {});
  s.frames.restore();
  assert.ok(s.draw());
  assert.equal(s.draw(), false);
  assert.deepEqual(s.sent[0], s.sent[1]);
  assert.deepEqual(
    s.calls.map((c) => c[2]),
    [false, false, true, false],
  );
});

test("showing, moving inside and closing a select can repaint a static frame", () => {
  const s = setup();
  s.draw();
  s.menu.visible = true;
  assert.ok(s.draw());
  assert.equal(s.draw(), false);
  assert.ok(s.draw(true));
  s.menu.visible = false;
  assert.ok(s.draw());
  assert.equal(s.draw(), false);
  assert.deepEqual(
    s.sent.map((s) => s[1]),
    [
      [0x12, 0x34, 0xab, 255],
      [0x89, 0x67, 0x45, 255],
      [0x89, 0x67, 0x45, 255],
      [0x12, 0x34, 0xab, 255],
    ],
  );
});

test("a missing or malformed compositor cannot silently fall back to snapshots", () => {
  assert.throws(() => setup({ unavailable: true }), /Missing Gecko/);
  const s = setup({ badSize: true });
  assert.throws(() => s.draw(), /Invalid Gecko/);
  assert.equal(s.sent.length, 0);
});
