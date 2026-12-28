// The browser process handles the native WebRTC prompt. Never let a
// background, extension or unregistered frame reach the default prompt or
// its remembered permissions. No device name or device ID leaves Gecko.
function installMedia(owners) {
  if (!manager || env.get("MELLOW_MEDIA") !== "1") return null;
  env.set("MELLOW_MEDIA", "");
  const { WebRTCParent } = ChromeUtils.importESModule(
    "resource:///actors/WebRTCParent.sys.mjs",
  );
  const actor = WebRTCParent.prototype;
  const destroy = actor.didDestroy;
  const attachedActors = new WeakMap();
  actor.didDestroy = function () {
    try {
      attachedActors.get(this)?.();
    } finally {
      destroy.call(this);
    }
  };
  actor.receiveMessage = function ({ name, data }) {
    const owner = owners.get(this.getBrowser());
    try {
      if (name === "webrtc:Request") {
        if (owner?.media?.ask(this, data)) return;
        owner?.emit("Refused");
      } else if (name === "webrtc:CancelRequest") {
        owner?.media?.cancelRequest(this, data);
      } else if (name === "webrtc:UpdateIndicators") {
        owner?.media?.update(this, data);
      } else if (name === "rtcpeer:Request") {
        this.sendAsyncMessage("rtcpeer:Deny", {
          windowID: data.windowID,
          callID: data.callID,
        });
      }
    } catch (error) {
      logFailure(error);
    }
    if (name === "webrtc:Request") this.denyRequest(data);
  };
  // Only enable this API once our handler is in place. Override defaults
  // for this process rather than saving grants to the engine profile.
  const prefs = Services.prefs;
  const defaults = prefs.getDefaultBranch(null);
  for (const [name, value] of [
    ["media.navigator.permission.disabled", false],
    ["media.navigator.permission.fake", true],
    ["media.peerconnection.enabled", false],
    ["media.getdisplaymedia.enabled", false],
    ["media.getusermedia.screensharing.enabled", false],
    ["media.getusermedia.browser.enabled", false],
    ["media.setsinkid.enabled", false],
    ["media.navigator.mozgetusermedia.enabled", false],
    ["permissions.default.camera", 0],
    ["permissions.default.microphone", 0],
    ["media.navigator.enabled", true],
  ]) {
    if (typeof value === "boolean") defaults.setBoolPref(name, value);
    else defaults.setIntPref(name, value);
    prefs.lockPref(name);
    if (
      (typeof value === "boolean"
        ? prefs.getBoolPref(name)
        : prefs.getIntPref(name)) !== value
    )
      throw new Error("Cannot configure camera and microphone access.");
  }

  // Ask the content process to reject before enumerating devices unless
  // a review is in progress. The actor still checks every tab,
  // frame, device and gesture independently while this gate is open.
  const listening = new Set();
  const gates = [
    "media.getusermedia.camera.deny",
    "media.getusermedia.microphone.deny",
  ];
  for (const name of gates) defaults.setBoolPref(name, true);
  function review(attempt, enabled) {
    const wasBlocked = listening.size === 0;
    if (enabled) listening.add(attempt);
    else listening.delete(attempt);
    const blocked = listening.size === 0;
    if (wasBlocked !== blocked)
      for (const name of gates) defaults.setBoolPref(name, blocked);
  }
  return (host, send, ready) =>
    devicePrompt(host, send, ready, attachedActors, review);
}

function mediaSelection(data) {
  if (
    !data.secure ||
    !data.isHandlingUserInput ||
    data.secondOrigin ||
    data.sharingScreen ||
    data.sharingAudio ||
    data.audioOutputDevices.length ||
    typeof data.callID !== "string" ||
    !data.callID
  )
    return null;
  const camera = data.videoInputDevices[0];
  const microphone = data.audioInputDevices[0];
  if (!camera && !microphone) return null;
  const types = [];
  const devices = [];
  if (camera) {
    if (camera.mediaSource !== "camera" || camera.scary) return null;
    types.push("Camera");
    devices.push(camera.deviceIndex);
  }
  if (microphone) {
    if (microphone.mediaSource !== "microphone" || microphone.scary)
      return null;
    types.push("Microphone");
    devices.push(microphone.deviceIndex);
  }
  if (
    !Array.isArray(data.requestTypes) ||
    types.length !== data.requestTypes.length ||
    types.some((type, i) => type !== data.requestTypes[i]) ||
    devices.some((v) => !Number.isSafeInteger(v) || v < 0) ||
    new Set(devices).size !== devices.length
  )
    return null;
  return { devices, kind: types.length === 2 ? "Both" : types[0] };
}

// Runs in the coordinator. Keep the final close acknowledgment here, where
// it survives destruction of the requesting browser window.
function devicePrompt(host, send, ready, attachedActors, review) {
  let offer = null;
  let release = null;
  function emit(value) {
    if (!release) send({ Capture: value });
  }
  function matches(attempt) {
    if (
      !attempt ||
      attempt !== offer ||
      !ready() ||
      performance.now() >= attempt.until
    )
      return false;
    const source = host.browsingContext?.currentWindowGlobal;
    return (
      source === attempt.source &&
      source?.isCurrentGlobal &&
      source.documentPrincipal.isContentPrincipal &&
      source.documentPrincipal.originNoSuffix === attempt.origin &&
      source.documentURI?.spec === attempt.url &&
      host.currentURI?.spec === attempt.url
    );
  }
  // CamerasParent consumes this internal permission once for a hardware
  // camera. It is separate from site permissions and the OS prompt. Clean
  // up any unconsumed entry on failure, cancellation or simulated capture.
  function releaseCamera(attempt) {
    if (!attempt?.cameraPrincipal) return;
    clearTimeout(attempt.cameraTimer);
    const principal = attempt.cameraPrincipal;
    attempt.cameraPrincipal = null;
    try {
      Services.perms.removeFromPrincipal(principal, "MediaManagerVideo");
    } catch (error) {
      logFailure(error);
    }
  }
  function finish(attempt, deny = false) {
    if (!attempt || offer !== attempt) return;
    offer = null;
    review(attempt, false);
    releaseCamera(attempt);
    clearTimeout(attempt.timer);
    if (attempt.actor) attachedActors.delete(attempt.actor);
    if (deny && attempt.reply && !attempt.granted) {
      try {
        attempt.actor.denyRequest(attempt.reply);
      } catch (error) {
        logFailure(error);
      }
    }
    if (release) release();
    else emit({ Ended: attempt.id });
  }
  function cancel() {
    if (!offer?.granted) finish(offer, true);
  }
  function expire(attempt, delay) {
    clearTimeout(attempt.timer);
    attempt.until = performance.now() + delay;
    attempt.timer = setTimeout(() => finish(attempt, true), delay);
  }
  function listen({ id, origin }) {
    if (offer?.id === id) return;
    if (!offer && ready()) {
      const url = host.currentURI?.spec;
      const source = host.browsingContext?.currentWindowGlobal;
      if (source && web(url) && new URL(url).origin === origin) {
        offer = { id, origin, source, url, gesture: 0 };
        expire(offer, 60000);
        if (matches(offer)) {
          review(offer, true);
          emit({ Listening: id });
          return;
        }
        cancel();
        return;
      }
    }
    emit({ Ended: id });
  }
  function ask(actor, data) {
    const a = offer;
    if (
      !a ||
      a.actor ||
      actor.browsingContext !== host.browsingContext ||
      actor.manager !== a.source ||
      actor.manager.outerWindowId !== data.windowID ||
      data.documentURI !== a.url ||
      performance.now() >= a.gesture ||
      !matches(a)
    )
      return false;
    const selection = mediaSelection(data);
    if (!selection) return false;
    review(a, false);
    a.actor = actor;
    attachedActors.set(actor, () => finish(a));
    a.reply = { callID: data.callID, windowID: data.windowID };
    a.indices = selection.devices;
    a.request = { id: a.id, origin: a.origin, devices: selection.kind };
    expire(a, 30000);
    emit({ Asked: a.request });
    return true;
  }
  async function allow({ id, origin, devices }) {
    const a = offer;
    if (!a || a.id !== id || a.checking || a.granted) return;
    try {
      if (
        !a.request ||
        a.origin !== origin ||
        a.request.devices !== devices ||
        !matches(a)
      )
        return finish(a, true);
      a.checking = true;
      const allowed = await a.actor.checkOSPermission(
        devices !== "Microphone",
        devices !== "Camera",
        false,
      );
      if (!allowed || !matches(a)) return finish(a, true);
      clearTimeout(a.timer);
      if (devices !== "Microphone") {
        const principal = a.source.documentPrincipal;
        const perms = Services.perms;
        if (
          perms.testExactPermissionFromPrincipal(
            principal,
            "MediaManagerVideo",
          ) !== perms.UNKNOWN_ACTION
        )
          return finish(a, true);
        perms.addFromPrincipal(
          principal,
          "MediaManagerVideo",
          perms.ALLOW_ACTION,
          perms.EXPIRE_SESSION,
        );
        a.cameraPrincipal = principal;
        a.cameraTimer = setTimeout(() => releaseCamera(a), 30000);
      }
      a.actor.sendAsyncMessage("webrtc:Allow", {
        ...a.reply,
        devices: a.indices,
      });
      a.granted = true;
      emit({ Granted: a.request });
    } catch (error) {
      logFailure(error);
      if (!a.granted) finish(a, true);
    }
  }
  return {
    command(c) {
      if (c.Listen) listen(c.Listen);
      else if (c.Allow) allow(c.Allow);
      else if (c.Cancel === offer?.id) cancel();
    },
    input() {
      if (offer && !offer.actor && ready())
        offer.gesture = performance.now() + 3000;
    },
    ask,
    cancel,
    cancelRequest(actor, id) {
      if (actor === offer?.actor && id === offer.reply.callID && !offer.granted)
        finish(offer);
    },
    update(actor, data) {
      const a = offer;
      if (!a?.granted || a.actor !== actor) return;
      if (data.remove) {
        // recording-window-ended carries the outer ID as a string, even
        // when starting failed or the page immediately stopped the track.
        // Ignore an empty interim indicator while permission is in flight.
        if (data.windowId === String(a.reply.windowID)) finish(a);
        return;
      }
      if (
        data.windowId !== a.source.innerWindowId ||
        (!data.camera && !data.microphone)
      )
        return;
      if (data.camera) releaseCamera(a);
      const devices = data.camera
        ? data.microphone
          ? "Both"
          : "Camera"
        : "Microphone";
      emit({ InUse: { id: a.id, devices } });
    },
    close(done) {
      cancel();
      if (!offer) return false;
      release = done;
      releaseCamera(offer);
      try {
        offer.actor.sendAsyncMessage(
          "webrtc:StopSharing",
          offer.source.innerWindowId,
        );
      } catch (error) {
        logFailure(error);
      }
      return true;
    },
  };
}
