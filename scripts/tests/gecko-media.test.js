"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");
const source = fs.readFileSync(
  path.resolve(__dirname, "../../helpers/gecko/capture.js"),
  "utf8",
);
const origin = "https://example.test:8443";
const url = origin + "/call";
const id = 1;

function setup() {
  let now = 0;
  let active = true;
  const timers = new Map(),
    messages = [],
    events = [],
    prefs = new Map();
  const owners = new Map();
  const grants = new Set();
  const manager = {
    outerWindowId: 48,
    innerWindowId: 62,
    isCurrentGlobal: true,
    documentURI: { spec: url },
    documentPrincipal: { isContentPrincipal: true, originNoSuffix: origin },
  };
  const host = {
    currentURI: { spec: url },
    browsingContext: { currentWindowGlobal: manager },
  };
  class WebRTCParent {
    constructor() {
      this.manager = manager;
      this.browsingContext = host.browsingContext;
    }
    getBrowser() {
      return host;
    }
    denyRequest({ callID }) {
      messages.push(["deny", callID]);
    }
    sendAsyncMessage(name, data) {
      messages.push([name, structuredClone(data)]);
    }
    checkOSPermission() {
      return true;
    }
    didDestroy() {}
    request(overrides = {}) {
      this.receiveMessage({
        name: "webrtc:Request",
        data: {
          secure: true,
          isHandlingUserInput: true,
          callID: "one",
          windowID: 48,
          documentURI: url,
          requestTypes: ["Camera", "Microphone"],
          videoInputDevices: [{ mediaSource: "camera", deviceIndex: 2 }],
          audioInputDevices: [{ mediaSource: "microphone", deviceIndex: 0 }],
          audioOutputDevices: [],
          ...overrides,
        },
      });
    }
  }
  const install = vm.runInNewContext(source + "\ninstallMedia", {
    URL,
    manager: true,
    env: { get: () => "1", set: () => {} },
    performance: { now: () => now },
    setTimeout(cb, delay) {
      timers.set(cb, now + delay);
      return cb;
    },
    clearTimeout(cb) {
      timers.delete(cb);
    },
    web: (value) => value === url,
    logFailure: (error) => {
      throw error;
    },
    ChromeUtils: { importESModule: () => ({ WebRTCParent }) },
    Services: {
      perms: {
        ALLOW_ACTION: 1,
        UNKNOWN_ACTION: 0,
        EXPIRE_SESSION: 2,
        testExactPermissionFromPrincipal: (principal) =>
          grants.has(principal) ? 1 : 0,
        addFromPrincipal(principal, name, value, expiry) {
          assert.equal(principal, manager.documentPrincipal);
          assert.deepEqual([name, value, expiry], ["MediaManagerVideo", 1, 2]);
          grants.add(principal);
        },
        removeFromPrincipal(principal, name) {
          assert.equal(name, "MediaManagerVideo");
          grants.delete(principal);
        },
      },
      prefs: {
        getDefaultBranch: () => ({
          setBoolPref: prefs.set.bind(prefs),
          setIntPref: prefs.set.bind(prefs),
        }),
        getBoolPref: prefs.get.bind(prefs),
        getIntPref: prefs.get.bind(prefs),
        lockPref: () => {},
      },
    },
  });
  const actor = new WebRTCParent();
  const emit = (e) => events.push(structuredClone(e));
  const media = install(owners)(host, emit, () => active);
  owners.set(host, { media, emit });
  const advance = (ms) => {
    now += ms;
    for (const [cb, when] of timers) if (now >= when) cb();
  };
  const listen = () => media.command({ Listen: { id, origin } });
  const allow = (devices = "Both") =>
    media.command({ Allow: { id, origin, devices } });
  return {
    actor,
    listen,
    allow,
    manager,
    media,
    events,
    owners,
    grants,
    messages,
    prefs,
    advance,
    hide: () => {
      active = false;
    },
  };
}

test("Gecko declines embedded frames, unsupported sources and expired gestures", () => {
  const { actor, listen, media, events, messages, prefs, advance, owners } =
    setup();
  const gate = "media.getusermedia.camera.deny";
  assert.equal(prefs.get(gate), true);
  actor.request();
  listen();
  assert.equal(prefs.get(gate), false);
  actor.request();
  media.input();
  new actor.constructor().request({ windowID: 49 });
  const frame = new actor.constructor();
  frame.browsingContext = { parent: actor.browsingContext };
  frame.request();
  for (const data of [
    { secure: false },
    { isHandlingUserInput: false },
    { documentURI: origin },
    { secondOrigin: origin },
    { sharingAudio: true },
    { sharingScreen: true },
    { videoInputDevices: [{ mediaSource: "screen", deviceIndex: 1 }] },
    { requestTypes: ["Camera"] },
    { audioOutputDevices: [{}] },
    { audioInputDevices: [{ mediaSource: "microphone", deviceIndex: 2 }] },
  ])
    actor.request(data);
  advance(3000);
  actor.request();
  assert.equal(messages.length, 15);
  assert(messages.every(([result]) => result === "deny"));
  advance(57000);
  assert.equal(prefs.get(gate), true);
  assert.equal(events.at(-1).Capture.Ended, id);
  owners.clear();
  actor.request({ callID: "unregistered" });
  assert.deepEqual(messages.at(-1), ["deny", "unregistered"]);
});

test("an OS response cannot revive an expired, hidden or replaced document", async () => {
  for (const change of [
    "timeout",
    "hide",
    "cancel",
    "navigation",
    "denied",
    "destroyed",
  ]) {
    const {
      actor,
      listen,
      media,
      manager,
      events,
      messages,
      advance,
      hide,
      allow,
    } = setup();
    listen();
    media.input();
    actor.request();
    assert.equal(events.at(-1).Capture.Asked.devices, "Both");
    let resolve;
    const os = new Promise((reply) => {
      resolve = reply;
    });
    actor.checkOSPermission = () => os;
    allow();
    if (change === "timeout") advance(30000);
    if (change === "hide") hide();
    if (change === "cancel") media.cancel();
    if (change === "navigation") manager.documentURI.spec += "#next";
    if (change === "destroyed") actor.didDestroy();
    resolve(change !== "denied");
    await new Promise(setImmediate);
    assert.equal(events.at(-1).Capture.Ended, id);
    assert.deepEqual(messages, change === "destroyed" ? [] : [["deny", "one"]]);
  }
});

test("only a matching one-time reply works, then shutdown waits for actor destruction", async () => {
  const { actor, media, events, messages, prefs, listen, allow, grants } =
    setup();
  listen();
  media.input();
  actor.request();
  assert.equal(prefs.get("media.getusermedia.camera.deny"), true);
  allow("Camera");
  assert.equal(grants.size, 0);
  assert.deepEqual(messages.pop(), ["deny", "one"]);
  listen();
  media.input();
  actor.request({ callID: "two" });
  allow();
  allow();
  await new Promise(setImmediate);
  assert.deepEqual(messages, [
    ["webrtc:Allow", { callID: "two", windowID: 48, devices: [2, 0] }],
  ]);
  assert.equal(grants.size, 1);
  assert.deepEqual(events.at(-1).Capture.Granted, {
    id,
    origin,
    devices: "Both",
  });
  actor.receiveMessage({
    name: "webrtc:UpdateIndicators",
    data: { remove: true, windowId: "47" },
  });
  assert.equal(events.at(-1).Capture.Granted.id, id);
  let closed = 0;
  assert(media.close(() => closed++));
  assert.equal(closed, 0);
  assert.equal(grants.size, 0);
  assert.deepEqual(messages.at(-1), ["webrtc:StopSharing", 62]);
  actor.didDestroy();
  assert.equal(closed, 1);
});
