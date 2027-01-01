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
  const frames = make(menu, canvas, ctx, textures, true);
  return {
    calls,
    sizes,
    sent,
    canvas,
    menu,
    frames,
    draw: (invalid = false) => frames.draw(1, 1, 1, invalid),
    repeat: () => frames.draw(1, 1, 1, false, true),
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
  assert.ok(s.repeat());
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
  assert.ok(right.repeat());
  assert.equal(right.sent[1][0][4], 3);
  assert.equal(textures.next(), 0);
  assert.ok(right.repeat());
  assert.deepEqual(right.sent[2][1], [0x12, 0x34, 0xab, 255]);
  textures.received(2);
  assert.ok(right.repeat());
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

// There is only one scheduled capture. Advance one draw at a time and
// let its asynchronous actor replies finish unless a test holds one.
const idle = () => new Promise(setImmediate);
const small = { width: 320, height: 240, scale: 1024 };
const large = { width: 480, height: 320, scale: 1024 };

function surfaceSetup(mode = "compositor") {
  const sent = [];
  const frame = { ...small, fresh: true, pixel: 0x12 };
  const style = { setProperty() {} };
  const viewport = [320, 240, 1];
  let timer, rect, held;
  let due = 0;
  let reads = 0;
  let wakeups = 0;
  let drawn = 0;
  let painted = 0;
  const pauses = [];
  let now = 1000;
  function size(width, height) {
    rect = { width, height };
  }
  function reply(name, value) {
    if (held?.name !== name) return Promise.resolve(value);
    const gate = held;
    held = null;
    return new Promise((resolve) => {
      gate.release = (result = value) => resolve(result);
    });
  }
  const page = {
    innerWindowId: 10,
    getActor: () => ({
      sendQuery: (name) => reply(name, name === "Viewport" ? viewport : true),
    }),
    drawSnapshot: (bounds) => reply("Snapshot", { ...bounds, close() {} }),
  };
  const context = {
    Ci: {},
    LINE: 40,
    Services: { prefs: { getIntPref: () => 40 } },
    DOMRect: class {
      constructor(x, y, width, height) {
        this.width = width;
        this.height = height;
      }
    },
    Date: { now: () => now },
    setTimeout(fn, ms) {
      timer = fn;
      due = now + ms;
      return 1;
    },
    clearTimeout() {
      timer = null;
    },
    nativeWayland: false,
    attached: null,
    closed: false,
    env: {
      get: (name) =>
        (name === "MELLOW_HEADLESS_COMPOSITOR" && mode === "compositor") ||
        (name === "MELLOW_HEADLESS_SNAPSHOT" && mode === "snapshot")
          ? "1"
          : "",
    },
    document: {
      documentElement: { style },
      getElementById: () => null,
      createElementNS: () => ({
        getContext: () => ({
          drawImage() {},
          setTransform() {},
          DRAWWINDOW_DRAW_CARET: 1,
          DRAWWINDOW_DO_NOT_FLUSH: 2,
          DRAWWINDOW_DRAW_VIEW: 4,
          DRAWWINDOW_USE_WIDGET_LAYERS: 8,
          drawWindow(...args) {
            // Gecko silently leaves the page out if one of these is missing.
            assert.equal(args[6], 15);
            painted = frame.pixel;
            reads++;
            // Gecko draws again to answer.
            drawn += 4;
          },
          getImageData: (x, y, w, h) => {
            const data = new Uint8ClampedArray(w * h * 4);
            // Red comes first here and blue comes first on the wire.
            data[2] = painted;
            if (frame.dot) data[frame.dot * 4] = 0xff;
            return { data };
          },
        }),
      }),
      synchronouslyUpdateRemoteBrowserDimensions() {},
    },
    browser: {
      style,
      currentURI: { spec: "https://example.test/" },
      fullZoom: 1,
      browsingContext: { currentWindowGlobal: page },
      getBoundingClientRect: () => rect,
    },
    window: {
      devicePixelRatio: 1,
      resizeTo: size,
      docShell: { treeOwner: { QueryInterface: () => ({ setSize: size }) } },
      windowUtils: {
        startFrameTimeRecording: () => drawn,
        stopFrameTimeRecording: (start) => new Array(drawn - start),
        takeMellowFrame(w, h, repeat) {
          if (
            w !== frame.width ||
            h !== frame.height ||
            (!frame.fresh && !repeat)
          )
            return null;
          frame.fresh = false;
          const pixels = new Uint8Array(w * h * 4);
          pixels[0] = frame.pixel;
          return pixels.buffer;
        },
      },
    },
    socket: { bufferedAmount: 0 },
    pause: () => new Promise((resolve) => pauses.push(resolve)),
    web: () => true,
    dropdown: () => ({ hide() {}, paint() {} }),
    quit: assert.fail,
    transmit(header, pixels) {
      const canvas = new DataView(header).getUint8(3) === 0x32;
      assert.equal(canvas, mode === "readback");
      sent.push([
        new DataView(header).getUint32(4, true),
        new Uint8Array(pixels)[canvas ? 2 : 0],
      ]);
    },
  };
  const surface = vm.runInNewContext(
    source + "\n" + surfaceSource + "\nmakeSurface()",
    context,
  );
  surface.resize(small);
  return {
    surface,
    frame,
    page,
    sent,
    viewport,
    async wait() {
      pauses.splice(0).forEach((resolve) => resolve());
      await idle();
    },
    hold(name) {
      held = { name };
      return held;
    },
    get reads() {
      return reads;
    },
    get wakeups() {
      return wakeups;
    },
    // Let the time pass. Something can happen on every millisecond.
    async run(ms, each = () => {}) {
      for (const end = now + ms; now < end; now++) {
        if (each(now)) drawn++;
        if (!timer || due > now) continue;
        const draw = timer;
        timer = null;
        wakeups++;
        draw();
        await idle();
      }
    },
    async step(count) {
      now += 1500;
      const draw = timer;
      timer = null;
      draw();
      await idle();
      assert.equal(sent.length, count);
    },
  };
}

for (const mode of ["compositor", "readback", "snapshot"]) {
  test(
    mode + " repeats unchanged pixels once after a quick reversal",
    async () => {
      const { surface, step } = surfaceSetup(mode);
      await step(1);
      await step(1);
      surface.resize(large);
      surface.resize(small);
      await step(2);
      await step(2);
      surface.zoom(125);
      surface.zoom(100);
      await step(3);
      await step(3);
    },
  );
}

test("a new document cannot repeat the previous compositor frame", async () => {
  const { surface, frame, page, sent, step } = surfaceSetup();
  await step(1);
  surface.resize(large);
  page.innerWindowId++;
  surface.resize(small);
  await step(1);
  frame.fresh = true;
  frame.pixel = 0x23;
  await step(2);
  assert.deepEqual(sent[1], [320, 0x23]);
});

test("reading back never shows the previous page under a new address", async () => {
  const { surface, frame, page, sent, hold, step } = surfaceSetup("readback");
  await step(1);
  // The same pixels need no second trip.
  await step(1);
  page.innerWindowId++;
  const gate = hold("Flushed");
  surface.wake();
  await step(1);
  frame.pixel = 0x23;
  gate.release();
  await idle();
  assert.deepEqual(sent[1], [320, 0x23]);
});

test("a page that leaves without an answer cannot stop the next one", async () => {
  const { surface, frame, page, sent, hold, step, wait } =
    surfaceSetup("readback");
  await step(1);
  page.innerWindowId++;
  hold("Flushed");
  surface.wake();
  await step(1);
  surface.active.browsingContext.currentWindowGlobal = {
    ...page,
    innerWindowId: 20,
  };
  frame.pixel = 0x41;
  await wait();
  await step(2);
  assert.deepEqual(sent[1], [320, 0x41]);
});

test("a single new pixel anywhere is enough to send a frame", async () => {
  const { surface, frame, sent, step } = surfaceSetup("readback");
  await step(1);
  await step(1);
  for (const at of [1, 60, 62, 320 * 240 - 1]) {
    frame.dot = at;
    surface.invalidate();
    await step(sent.length + 1);
    await step(sent.length);
  }
});

test("a page at rest is never read back", async () => {
  const s = surfaceSetup("readback");
  await s.step(1);
  // The first seconds can hold a few questions. After that, one every two
  // seconds is left for movement that no page announces.
  await s.run(1_000);
  const before = s.reads;
  await s.run(120_000);
  assert.equal(s.reads, before);
  assert.ok(s.wakeups < 80, s.wakeups + " wakeups in two minutes");
  // A hidden tab has nothing to do at all.
  s.surface.suspend(true);
  const asleep = s.wakeups;
  await s.run(60_000);
  assert.ok(s.wakeups - asleep <= 1);
});

test("an image that lands right behind a look is not lost", async () => {
  const s = surfaceSetup("readback");
  await s.step(1);
  await s.run(5_000);
  const before = s.reads;
  s.frame.dot = 5;
  s.surface.invalidate();
  await s.run(20, () => s.reads > before && s.frame.dot === 5 && (s.frame.dot = 9));
  assert.equal(s.frame.dot, 9);
  assert.equal(s.sent.length, 2);
  await s.run(1_000);
  assert.equal(s.sent.length, 3);
  // One more look at the new image, and then none.
  const after = s.reads;
  await s.run(60_000);
  assert.ok(s.reads - after <= 1);
});

test("a caret costs one look for each blink", async () => {
  const s = surfaceSetup("readback");
  await s.step(1);
  const before = s.reads;
  await s.run(10_000, (now) => {
    if (now % 500) return false;
    s.frame.dot = s.frame.dot ? 0 : 77;
    s.surface.invalidate();
    return true;
  });
  assert.ok(s.reads - before <= 21, s.reads - before + " reads");
});

test("movement in the compositor alone is found and followed", async () => {
  const s = surfaceSetup("readback");
  await s.step(1);
  await s.run(30_000);
  const before = s.reads;
  const move = (now) => now % 17 === 0 && ((s.frame.dot = now % 5000), true);
  await s.run(2_100, move);
  const found = s.reads;
  assert.ok(found > before);
  await s.run(1_000, move);
  assert.ok(s.reads - found > 50, s.reads - found + " reads in a second");
  await s.run(200);
  const rest = s.reads;
  await s.run(60_000);
  assert.ok(s.reads - rest <= 2);
});

test("drawing that changes nothing in view is soon left alone", async () => {
  const s = surfaceSetup("readback");
  await s.step(1);
  await s.run(10_000, (now) => now % 17 === 0);
  const before = s.reads;
  await s.run(20_000, (now) => now % 17 === 0);
  assert.ok(s.reads - before <= 12, s.reads - before + " reads");
});

test("a page that comes back sends its image again", async () => {
  const { surface, step } = surfaceSetup("readback");
  await step(1);
  surface.suspend(true);
  surface.suspend(false);
  await step(2);
  await step(2);
});

test("a paint that finishes after navigation cannot resume the previous page", async () => {
  const { surface, page, sent, hold, step } = surfaceSetup();
  await step(1);
  const gate = hold("Painted");
  surface.resize(small);
  await step(1);
  surface.active.browsingContext.currentWindowGlobal = {
    ...page,
    innerWindowId: 20,
  };
  gate.release();
  await idle();
  assert.equal(sent.length, 1);
  await step(1);
});

test("compositor waits for matching content, backing size and zoom paint", async () => {
  const { surface, frame, viewport, step, hold, sent } = surfaceSetup();
  await step(1);
  surface.resize(large);
  await step(1);
  viewport.splice(0, 3, 480, 320, 1);
  await step(1);
  Object.assign(frame, large, { fresh: true });
  await step(2);
  assert.equal(sent[1][0], 480);
  const paint = hold("Painted");
  surface.zoom(125);
  viewport.splice(0, 3, 384, 256, 1.25);
  await step(2);
  paint.release(false);
  await idle();
  assert.equal(sent.length, 2);
  frame.pixel = 0x55;
  await step(3);
  assert.deepEqual(sent[2], [480, 0x55]);
});

for (const name of ["Viewport", "Painted", "Snapshot"]) {
  test("a reversal cancels an outstanding " + name + " reply", async () => {
    const { surface, hold, step, sent } = surfaceSetup(
      name === "Snapshot" ? "snapshot" : "compositor",
    );
    await step(1);
    const gate = hold(name);
    if (name !== "Snapshot") surface.resize(small);
    await step(1);
    if (name === "Viewport") {
      surface.zoom(125);
      surface.zoom(100);
    } else {
      surface.resize(large);
      surface.resize(small);
    }
    gate.release();
    await idle();
    assert.equal(sent.length, 1);
    await step(2);
    await step(2);
  });
}
