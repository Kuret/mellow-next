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

function setup({ badSize, unavailable, textures, handle } = {}) {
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
          : (width, height, repeat, offer) => {
              calls.push([width, height, repeat, offer]);
              if (badSize) return new ArrayBuffer(7);
              if (!repeat && !fresh) return null;
              fresh = false;
              if (offer && handle !== undefined) return handle;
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
  const frames = make(menu, canvas, ctx, textures);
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
function offers(acknowledgeMellowFrames = () => true) {
  return vm.runInNewContext(source + "\ntextureOffers")({
    acknowledgeMellowFrames,
  });
}

test("sibling windows share a bounded transfer queue through late receipts", () => {
  const released = [];
  const textures = offers((n) => released.push(n));
  const left = setup({ textures, handle: 0x1234 });
  const right = setup({ textures, handle: 0x2345 });
  assert.ok(left.draw());
  assert.deepEqual(left.sent[0], [
    [
      77, 76, 84, 49, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0x34,
      0x12, 0, 0, 0, 0, 0, 0,
    ],
    [],
  ]);
  assert.equal(left.draw(), false);
  assert.ok(right.draw());
  assert.equal(right.sent[0][0][4], 2);
  right.frames.restore();
  assert.ok(right.draw());
  assert.equal(right.sent[1][0][4], 3);
  assert.equal(textures.next(), 0);
  right.frames.restore();
  assert.ok(right.draw());
  assert.deepEqual(right.sent[2][1], [0x12, 0x34, 0xab, 255]);
  textures.received(2);
  right.frames.restore();
  assert.ok(right.draw());
  assert.equal(right.sent[3][0][4], 4);
  textures.received(4);
  assert.deepEqual(released, [2, 4]);
});

test("an overlay or a failed export still delivers pixels without an offer", () => {
  const textures = offers();
  const fallback = setup({ textures });
  assert.ok(fallback.draw());
  assert.equal(textures.next(), 1);
  assert.deepEqual(fallback.sent[0][1], [0x12, 0x34, 0xab, 255]);
  const s = setup({ textures, handle: 4 });
  s.menu.visible = true;
  assert.ok(s.draw());
  assert.deepEqual(s.sent[0][1], [0x89, 0x67, 0x45, 255]);
  assert.equal(textures.next(), 1);
  s.menu.visible = false;
  assert.ok(s.draw());
  assert.equal(s.sent[1][0][4], 1);
});

test("texture transfers reject pseudo handles, gaps and stale receipts", () => {
  const t = offers();
  for (const handle of [0, -1, 0x80000000, 0xffffffff, 3.2, "92"]) {
    assert.throws(() => t.packet(1, 2, 3, handle), /offer/);
  }
  assert.throws(() => t.packet(2, 2, 3, 92), /offer/);
  assert.throws(() => t.received(1), /receipt/);
  t.packet(1, 2, 3, 92);
  for (const id of [-1, 0, 0.5, 2, "1"]) {
    assert.throws(() => t.received(id), /receipt/);
  }
  t.received(1);
  assert.throws(() => t.received(1), /receipt/);
  const failed = offers(() => false);
  failed.packet(1, 2, 3, 92);
  assert.throws(() => failed.received(1), /receipt/);
});
