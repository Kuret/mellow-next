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

const surfaceSource = fs.readFileSync(
  path.resolve(__dirname, "../../helpers/gecko/surface.js"),
  "utf8",
);

function surfaceSetup({ direct = true } = {}) {
  const framesSent = [];
  const timers = new Map();
  let nextTimer = 1;
  let now = 1000;
  let compositorFresh = true;
  let compositorSize = [320, 240];
  let compositorPixel = [0x12, 0x34, 0xab, 255];
  let viewport = { width: 320, height: 240, ratio: 1 };
  let chromeRect = { width: 320, height: 240 };
  let pendingQuery = null;
  let pendingSnapshot = null;
  const snapshotPixel = [0xab, 0x34, 0x12, 255];

  const actor = {
    sendQuery(name) {
      if (pendingQuery && pendingQuery.name === name) {
        const entry = pendingQuery;
        pendingQuery = null;
        return new Promise((resolve) => {
          entry.resolve = resolve;
        });
      }
      if (name === "Viewport") {
        return Promise.resolve([
          viewport.width,
          viewport.height,
          viewport.ratio,
        ]);
      }
      if (name === "Painted") return Promise.resolve(true);
      throw new Error("Unexpected query: " + name);
    },
  };
  const globalWindow = {
    innerWindowId: 10,
    getActor: (name) => {
      assert.equal(name, "Mellow");
      return actor;
    },
    drawSnapshot(rect, scale) {
      const width = Math.round(rect.width * scale);
      const height = Math.round(rect.height * scale);
      const snap = {
        width,
        height,
        pixel: [...snapshotPixel],
        close() {},
      };
      if (pendingSnapshot) {
        const entry = pendingSnapshot;
        pendingSnapshot = null;
        return new Promise((resolve) => {
          entry.resolve = () => resolve(snap);
        });
      }
      return Promise.resolve(snap);
    },
  };
  const browser = {
    style: { setProperty() {} },
    currentURI: { spec: "https://example.test/" },
    fullZoom: 1,
    browsingContext: { currentWindowGlobal: globalWindow },
    getBoundingClientRect: () => ({ ...chromeRect }),
  };
  const canvas = {
    width: 0,
    height: 0,
    pixel: null,
    getContext() {
      return {
        drawImage(snap) {
          canvas.pixel = snap.pixel;
        },
        getImageData(_x, _y, w, h) {
          const data = new Uint8ClampedArray(w * h * 4);
          for (let i = 0; i < data.length; i += 4) data.set(canvas.pixel, i);
          return { data };
        },
      };
    },
  };
  const win = {
    devicePixelRatio: 1,
    resizeTo(w, h) {
      chromeRect = { width: w, height: h };
    },
    windowUtils: {
      takeMellowFrame(width, height, repeat) {
        if (
          width !== compositorSize[0] ||
          height !== compositorSize[1] ||
          (!compositorFresh && !repeat)
        )
          return null;
        compositorFresh = false;
        const buf = new Uint8Array(width * height * 4);
        for (let i = 0; i < buf.length; i += 4) buf.set(compositorPixel, i);
        return buf.buffer;
      },
    },
    docShell: {
      treeOwner: {
        QueryInterface: () => ({
          setSize(w, h) {
            chromeRect = {
              width: w / win.devicePixelRatio,
              height: h / win.devicePixelRatio,
            };
          },
        }),
      },
    },
  };
  const context = {
    Ci: {},
    DOMRect: class {
      constructor(x, y, width, height) {
        this.x = x;
        this.y = y;
        this.width = width;
        this.height = height;
      }
    },
    Date: { now: () => now },
    setTimeout(fn, delay) {
      const id = nextTimer++;
      timers.set(id, { fn, at: now + delay });
      return id;
    },
    clearTimeout(id) {
      timers.delete(id);
    },
    nativeWayland: false,
    attached: null,
    closed: false,
    env: {
      get: (key) =>
        key === "MELLOW_HEADLESS_COMPOSITOR" && direct ? "1" : "",
    },
    document: {
      documentElement: { style: { setProperty() {} } },
      getElementById: () => null,
      createElementNS: () => canvas,
      synchronouslyUpdateRemoteBrowserDimensions() {},
    },
    browser,
    window: win,
    socket: { bufferedAmount: 0 },
    web: () => true,
    dropdown: () => ({
      visible: false,
      hide() {},
      paint() {},
    }),
    Services: { prefs: { setStringPref() {} } },
    logFailure(error) {
      throw error;
    },
    quit(error) {
      throw error;
    },
    transmit(header, pixels) {
      const view = new DataView(header);
      framesSent.push({
        width: view.getUint32(4, true),
        height: view.getUint32(8, true),
        firstPixel: [...new Uint8Array(pixels, 0, 4)],
      });
    },
  };
  const surface = vm.runInNewContext(
    source + "\n" + surfaceSource + "\nmakeSurface()",
    context,
  );
  async function flush() {
    for (let i = 0; i < 6; i++) await Promise.resolve();
  }
  async function step(advance = 300) {
    now += advance;
    for (const [id, entry] of [...timers]) {
      if (entry.at <= now) {
        timers.delete(id);
        entry.fn();
      }
    }
    await flush();
  }
  return {
    surface,
    framesSent,
    step,
    flush,
    setViewport(width, height, ratio = 1) {
      viewport = { width, height, ratio };
    },
    setCompositor(width, height, fresh, pixel = compositorPixel) {
      compositorSize = [width, height];
      compositorFresh = fresh;
      compositorPixel = pixel;
    },
    holdQuery(name) {
      const entry = { name, resolve: null };
      pendingQuery = entry;
      return entry;
    },
    holdSnapshot() {
      const entry = { resolve: null };
      pendingSnapshot = entry;
      return entry;
    },
  };
}

test("back-to-back resizes and zooms returning to identical pixels still emit a compositor frame", async () => {
  const s = surfaceSetup({ direct: true });
  s.surface.resize({ width: 320, height: 240, scale: 1024 });
  await s.step();
  assert.equal(s.framesSent.length, 1);
  // Steady-state polling keeps deduplicating unchanged frames.
  await s.step();
  assert.equal(s.framesSent.length, 1);

  // Back-to-back resize returning to the same viewport with no fresh composite.
  s.surface.resize({ width: 480, height: 320, scale: 1024 });
  s.surface.resize({ width: 320, height: 240, scale: 1024 });
  await s.step();
  assert.equal(s.framesSent.length, 2);
  await s.step();
  assert.equal(s.framesSent.length, 2);

  // Back-to-back zoom returning to the same zoom with no fresh composite.
  s.surface.zoom(125);
  s.surface.zoom(100);
  await s.step();
  assert.equal(s.framesSent.length, 3);
  await s.step();
  assert.equal(s.framesSent.length, 3);
});

test("compositor mode waits for the new viewport paint and discards stale in-flight captures", async () => {
  const s = surfaceSetup({ direct: true });
  s.surface.resize({ width: 320, height: 240, scale: 1024 });
  await s.step();
  assert.equal(s.framesSent.length, 1);

  // Stale content size blocks capture, and stale compositor buffer size is rejected.
  s.surface.resize({ width: 480, height: 320, scale: 1024 });
  await s.step();
  assert.equal(s.framesSent.length, 1);
  s.setViewport(480, 320, 1);
  await s.step();
  assert.equal(s.framesSent.length, 1);
  s.setCompositor(480, 320, true, [0x22, 0x33, 0x44, 255]);
  await s.step();
  assert.equal(s.framesSent.length, 2);
  assert.equal(s.framesSent[1].width, 480);
  await s.step();
  assert.equal(s.framesSent.length, 2);

  // Same-size zoom must not repeat stale 100% pixels before Painted completes,
  // and a failed Painted check retries rather than repeating stale pixels.
  const paintGate = s.holdQuery("Painted");
  s.surface.zoom(125);
  s.setViewport(384, 256, 1.25);
  await s.step();
  assert.ok(paintGate.resolve);
  assert.equal(s.framesSent.length, 2);
  paintGate.resolve(false);
  await s.flush();
  assert.equal(s.framesSent.length, 2);
  s.setCompositor(480, 320, false, [0x55, 0x66, 0x77, 255]);
  await s.step();
  assert.equal(s.framesSent.length, 3);
  assert.deepEqual(s.framesSent[2].firstPixel, [0x55, 0x66, 0x77, 255]);

  // A back-to-back zoom arriving while Viewport is in flight aborts it and
  // still emits a frame for the final generation.
  const viewportGate = s.holdQuery("Viewport");
  s.surface.zoom(150);
  await s.step();
  assert.ok(viewportGate.resolve);
  s.surface.zoom(125);
  viewportGate.resolve([384, 256, 1.25]);
  await s.flush();
  assert.equal(s.framesSent.length, 3);
  await s.step();
  assert.equal(s.framesSent.length, 4);
  await s.step();
  assert.equal(s.framesSent.length, 4);

  // A back-to-back resize arriving while Painted is in flight aborts it and
  // still emits a frame for the final generation.
  const secondPaint = s.holdQuery("Painted");
  s.surface.resize({ width: 480, height: 320, scale: 1024 });
  await s.step();
  assert.ok(secondPaint.resolve);
  s.surface.resize({ width: 320, height: 240, scale: 1024 });
  s.surface.resize({ width: 480, height: 320, scale: 1024 });
  secondPaint.resolve(true);
  await s.flush();
  assert.equal(s.framesSent.length, 4);
  await s.step();
  assert.equal(s.framesSent.length, 5);
  await s.step();
  assert.equal(s.framesSent.length, 5);
});

test("snapshot mode emits a new frame after resize or zoom even with an in-flight capture", async () => {
  const s = surfaceSetup({ direct: false });
  s.surface.resize({ width: 320, height: 240, scale: 1024 });
  await s.step();
  assert.equal(s.framesSent.length, 1);
  // Steady-state snapshot dedup suppresses identical pixels.
  await s.step(1500);
  assert.equal(s.framesSent.length, 1);

  // Back-to-back resize while a steady-state snapshot is in flight.
  const snapGate = s.holdSnapshot();
  await s.step(1500);
  assert.ok(snapGate.resolve);
  s.surface.resize({ width: 480, height: 320, scale: 1024 });
  s.surface.resize({ width: 320, height: 240, scale: 1024 });
  snapGate.resolve();
  await s.flush();
  assert.equal(s.framesSent.length, 1);
  await s.step();
  assert.equal(s.framesSent.length, 2);
  await s.step(1500);
  assert.equal(s.framesSent.length, 2);

  // Back-to-back zoom returning to identical pixels.
  s.surface.zoom(125);
  s.surface.zoom(100);
  await s.step();
  assert.equal(s.framesSent.length, 3);
  await s.step(1500);
  assert.equal(s.framesSent.length, 3);
});
