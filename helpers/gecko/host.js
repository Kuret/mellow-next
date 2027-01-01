// Loaded by our own browser window during startup. This code runs in the
// chrome process, never in the web document. The other end speaks only
// mellow-surface, not JavaScript, WebDriver or the remote debugger.
const env = Services.env;
const { takeView, listenToForms } = ChromeUtils.importESModule(
  "chrome://browser/content/MellowParent.sys.mjs",
);
const attached = takeView(window);
const textureHandshake = env.get("MELLOW_SURFACE").startsWith("v5:");
const manager = textureHandshake || env.get("MELLOW_SURFACE").startsWith("v4:");
const session = /^v[145]:([1-9]\d{0,4}):([a-zA-Z0-9]{48})$/.exec(
  env.get("MELLOW_SURFACE"),
);
env.set("MELLOW_SURFACE", "");
const nativeWayland =
  attached?.nativeWayland ??
  (env.get("MELLOW_WAYLAND") === "1" &&
    Services.appinfo.OS === "Linux" &&
    env.get("GDK_BACKEND") === "wayland" &&
    env.get("WAYLAND_DISPLAY") === "wayland-0");
env.set("MELLOW_WAYLAND", "");
const windowKey = manager && nativeWayland ? env.get("MELLOW_WINDOW_KEY") : "";
env.set("MELLOW_WINDOW_KEY", "");
if (
  (!attached && !session) ||
  (!nativeWayland &&
    !Cc["@mozilla.org/gfx/info;1"].getService(Ci.nsIGfxInfo).isHeadless) ||
  (!attached && Number(session[1]) > 65535)
)
  return;

const inspectable = attached?.inspectable ?? localToolsEnabled();
// Only a pane of a linked comparison may be asked about its controls. It
// can share this process and profile with tabs that never are.
const comparable = attached?.comparable ?? !manager;
const browser = gBrowser.selectedBrowser;
const socket =
  attached?.socket ??
  new TCPSocket("127.0.0.1", Number(session[1]), {
    binaryType: "arraybuffer",
  });
const encode = new TextEncoder();
const decode = new TextDecoder("utf-8", { fatal: true });
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const web = (value) => {
  if (
    typeof value !== "string" ||
    !/^https?:\/\//.test(value) ||
    /[\x00-\x1f\x7f-\x9f\\\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/u.test(
      value,
    ) ||
    encode.encode(value).length > 8192
  )
    return false;
  try {
    const url = new URL(value);
    return url.host && !url.username && !url.password;
  } catch {
    return false;
  }
};
let closed = false;
let discardCommands;
function logFailure(error) {
  if (
    error &&
    Services.prefs.getBoolPref("browser.dom.window.dump.enabled", false)
  ) {
    dump(
      "Mellow renderer " + String(error) + "\n" + (error.stack ?? "") + "\n",
    );
  }
}

function quit(error) {
  if (closed) return;
  logFailure(error);
  closed = true;
  discardCommands?.();
  if (attached) {
    attached.quit();
    return;
  }
  socket.closeImmediately();
  Services.startup.quit(Ci.nsIAppStartup.eForceQuit);
}

function transmit(header, pixels) {
  if (manager || closed || socket.readyState !== "open") return;
  if (attached) {
    if (!attached.live()) return;
    const routed = new Uint8Array(4 + header.byteLength);
    new DataView(routed.buffer).setUint32(0, attached.id, true);
    routed.set(new Uint8Array(header), 4);
    header = routed.buffer;
  }
  socket.send(header);
  // This routed copy may hold a private value, and the socket has its own.
  if (attached) new Uint8Array(header).fill(0);
  if (pixels) socket.send(pixels);
}

function emit(event) {
  if (closed || socket.readyState !== "open") return;
  const bytes = encode.encode(JSON.stringify(event));
  if (bytes.length > 96 * 1024) return;
  const buffer = new Uint8Array(8 + bytes.length);
  const header = new DataView(buffer.buffer);
  header.setUint32(0, 0x4d4c4531); // MLE1
  header.setUint32(4, bytes.length, true);
  buffer.set(bytes, 8);
  transmit(buffer.buffer);
}

if (attached) {
  window.addEventListener(
    "unload",
    () => {
      closed = true;
    },
    { once: true },
  );
  attached.ready(browser, startView(attached.blocker, attached.owners));
  return;
}
socket.onerror = () => quit(new Error("Surface connection failed."));
socket.onclose = () => quit();
socket.onopen = async () => {
  try {
    socket.send(session[2]);
    if (textureHandshake) {
      const pid = new DataView(new ArrayBuffer(4));
      pid.setUint32(0, Services.appinfo.processID, true);
      socket.send(pid.buffer);
    }
    session[2] = "";
    session[0] = "";
    session.input = "";
    await runBrowser();
  } catch (error) {
    quit(error);
  }
};

async function runBrowser() {
  ChromeUtils.registerWindowActor("Mellow", {
    parent: { esModuleURI: "chrome://browser/content/MellowParent.sys.mjs" },
    child: {
      esModuleURI: "chrome://browser/content/MellowChild.sys.mjs",
      events: {
        click: {},
        auxclick: {},
        DOMPopupBlocked: { capture: true },
        contextmenu: { capture: true },
        mousedown: { capture: true },
        mouseover: { capture: true },
        ...(!nativeWayland
          ? {
              MozAfterPaint: { capture: true },
              playing: { capture: true },
              animationstart: { capture: true },
              transitionstart: { capture: true },
              keydown: { capture: true },
            }
          : {}),
        select: { capture: true },
        pagehide: { capture: true, mozSystemGroup: true },
        visibilitychange: { capture: true, mozSystemGroup: true },
        blur: { capture: true, mozSystemGroup: true },
        focusin: { capture: true },
        focusout: { capture: true },
        input: { capture: true },
        selectionchange: { capture: true },
      },
    },
    matches: ["http://*/*", "https://*/*"],
    allFrames: true,
    messageManagerGroups: ["browsers"],
    safeForUntrustedWebProcess: true,
  });
  let blocker;
  try {
    blocker = await installBlocker();
  } catch (error) {
    return unusable(error);
  }
  const owners = new Map();
  const media = installMedia(owners);
  if (manager) installDropdownScale(owners);
  installPageDialogs(owners);
  installFilePicker(owners);
  const transfers = await installDownloads(owners);
  enforcePolicy(owners);
  listenForCommands(gated(blocker,
    manager
      ? profileController(blocker, owners, transfers, media, spareWindow())
      : startView(blocker, owners),
  ));
}

function startView(blocker, owners) {
  emit({ Version: Services.appinfo.version });
  const view = makeSurface();
  const icon = siteIcon();
  const find = findInPage(view);
  const protection = blocker.bind(window, browser, emit, attached?.filtering, attached?.space);
  const files = attached ? downloadController(attached.transfers) : null;
  const dialogs = attached
    ? pageDialogs(view, (open) => input.setDialog(open))
    : null;
  const uploads = attached
    ? fileChooser(view, attached.transfers.directory, (doc) => input.edited(doc))
    : null;
  const media = attached?.media?.(
    browser,
    emit,
    () =>
      !closed &&
      !hidden &&
      !loading &&
      !tools.focused &&
      view.active === browser &&
      attached.live(),
  );
  owners.set(browser, { emit, files, dialogs, uploads, media });
  guardTabs();
  browser.focus();
  view.wake();
  const tools = developerTools(view);
  const input = makeInput(view, tools, (action) => {
    if (
      !tools.focused &&
      ((action.Click?.down && action.Click.button === "Left") ||
        (action.Key?.down && [13, 32].includes(action.Key.code)))
    ) {
      media?.input();
      uploads?.input();
    }
    if (
      action.Click?.down ||
      action.Key?.down ||
      typeof action.Text === "string"
    )
      dialogs?.input();
  }, protection.popup);
  let navigation = 0;
  let previousTitle = "";
  let muted = false;
  let hidden = false;
  const reader = makeReader(
    () => !hidden && !tools.focused && view.active === browser,
  );
  function exitFullscreen() {
    if (document.fullscreenElement) document.exitFullscreen().catch(logFailure);
  }
  // Observe the privileged embedder, never a message or event emitted by
  // web content. F11 in the shell is independent of DOM fullscreen.
  function fullscreen(event) {
    if (!event.isTrusted || closed) return;
    const active = event.type === "MozDOMFullscreen:Entered";
    if (active && (hidden || view.active !== browser)) {
      exitFullscreen();
      return;
    }
    tools.present(active);
    emit({ Fullscreen: active });
    view.wake();
  }
  window.addEventListener("MozDOMFullscreen:Entered", fullscreen, true);
  window.addEventListener("MozDOMFullscreen:Exited", fullscreen, true);
  function applySound() {
    // Mute the inspected page even if an extension or toolbox has focus.
    const controller = browser.browsingContext?.mediaController;
    if (muted || hidden) controller?.mute();
    else controller?.unmute();
    emit({ Sound: { requested: muted, hidden, muted: browser.audioMuted } });
  }
  // A POST result is local to this device. A fresh choice for its verified
  // document (such as a one-time code) does not share the visit.
  view.forms = makeForms(id => !closed && !hidden && !checking &&
    committedWindowId === id && current === browser.currentURI?.spec &&
    view.active === browser && gBrowser.selectedBrowser === browser &&
    !tools.focused && (!attached || attached.live()), () => loading);
  window.addEventListener("unload", view.forms.stop, { once: true });
  let current = "";
  // A WindowGlobalParent owns its network channel. A WebRequest wrapper on
  // that channel can hold this browser element and its progress listener
  // alive after close. The inner window ID identifies the same document
  // without retaining the parent or depending on JS wrapper identity.
  let committedWindowId = null;
  let share = false;
  // A page missing from the back/forward cache gets a new document and a
  // new channel. Its history entry still names the original visit. Store
  // only those opaque IDs, never addresses or session history objects.
  const localVisits = new Set();
  const maxLocal = 128;
  let unknownLocal = false;
  let checking = null;
  function activeVisit() {
    try {
      return browser.browsingContext.activeSessionHistoryEntry?.navigationId?.toString();
    } catch {
      return null;
    }
  }
  function keepLocal(visit) {
    if (unknownLocal) return;
    if (!visit) {
      unknownLocal = true;
      return;
    }
    if (localVisits.has(visit)) return;
    if (localVisits.size >= maxLocal) {
      // Drop only visits Gecko itself has discarded. If the history
      // cannot be checked, keep this page local for its remaining life.
      try {
        const history = browser.browsingContext.sessionHistory;
        if (!history || history.count > maxLocal) {
          unknownLocal = true;
          return;
        }
        const retained = new Set();
        for (let i = 0; i < history.count; ++i) {
          retained.add(history.getEntryAtIndex(i).navigationId.toString());
        }
        if (!retained.has(visit)) {
          unknownLocal = true;
          return;
        }
        for (const id of localVisits) if (!retained.has(id)) localVisits.delete(id);
      } catch {
        unknownLocal = true;
        return;
      }
    }
    localVisits.add(visit);
  }
  let loading = false;
  function loadStatus() {
    emit({
      Loading: {
        running: loading,
        back: browser.canGoBack,
        forward: browser.canGoForward,
      },
    });
  }
  function reportTitle() {
    if (!current || browser.currentURI?.spec !== current) return;
    icon(current);
    const label = (browser.contentTitle || "")
      .replace(
        /[\x00-\x1f\x7f-\x9f\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/gu,
        " ",
      )
      .trim()
      .slice(0, 240);
    if (label && label !== previousTitle) {
      previousTitle = label;
      emit({ Title: { url: current, title: label } });
    }
  }
  function location(url, method, sameDocument) {
    if (!web(url)) return;
    const safe = method === "GET";
    if (sameDocument && current === url && share === safe) return;
    current = url;
    share = safe;
    previousTitle = "";
    if (!sameDocument) {
      find.reset();
      input.reset();
      reader.changed();
      if (muted || hidden) applySound();
    }
    emit({ Address: { url, share, same_document: sameDocument } });
    if (!sameDocument) {
      input.committed(committedWindowId);
      protection.committed();
    }
    view.wake();
    loadStatus();
  }
  const wp = Ci.nsIWebProgressListener;
  // A page can commit a redirect while the extension has focus. Subscribe
  // to the actual page, never the active tab or synthetic tab-switch events.
  const progress = {
    async onLocationChange(target, prog, request, uri, flags) {
      if (
        comparable &&
        target === browser &&
        !(flags & wp.LOCATION_CHANGE_SAME_DOCUMENT)
      )
        leaving.delete(prog?.browsingContext?.id);
      if (target !== browser || !prog?.isTopLevel) return;
      const source = browser.browsingContext?.currentWindowGlobal;
      // An inline replaceState can win the race with the first method query.
      // Resolve the channel again unless this exact document already committed.
      const sameDocument = !!(
        flags & wp.LOCATION_CHANGE_SAME_DOCUMENT &&
        source &&
        committedWindowId !== null &&
        committedWindowId === source.innerWindowId &&
        current
      );
      // Cancel the old document's input before awaiting the channel check.
      view.forms?.moved(sameDocument && !(flags & wp.LOCATION_CHANGE_ERROR_PAGE));
      if (!sameDocument || flags & wp.LOCATION_CHANGE_ERROR_PAGE)
        input.cancel();
      if (!web(uri?.spec)) return;
      media?.cancel();
      const observed = ++navigation;
      if (flags & wp.LOCATION_CHANGE_ERROR_PAGE) {
        emit({ Failure: { url: uri.spec, code: -2 } });
        return;
      }
      const visit = activeVisit();
      // A history restore can beat the original document's method reply.
      // Keep that unfinished visit local. Another notification for the
      // very same document may still finish its own check.
      if (
        checking &&
        (visit !== checking.visit || checking.windowId !== source?.innerWindowId)
      ) keepLocal(checking.visit);
      let method;
      if (sameDocument) {
        if (share) method = "GET";
      } else {
        // A refresh of a redirected form is a bodyless GET. It still
        // belongs to the local result, including after a cache restore.
        checking = { visit, windowId: source?.innerWindowId };
        const localReload = !!(flags & wp.LOCATION_CHANGE_RELOAD) && !share;
        committedWindowId = null;
        input.committed(null);
        current = "";
        share = false;
        try {
          const get = await source
            .getActor("Mellow")
            .sendQuery("IsGet", { localReload });
          if (get === true && !localReload) method = "GET";
        } catch {
          /* A missing or retired channel is private. */
        }
        if (
          closed ||
          observed !== navigation ||
          browser.currentURI?.spec !== uri.spec ||
          source !== browser.browsingContext.currentWindowGlobal
        )
          return;
      }
      checking = null;
      if (unknownLocal || !visit || localVisits.has(visit)) method = undefined;
      if (method !== "GET") keepLocal(visit);
      committedWindowId = source?.innerWindowId ?? null;
      location(uri.spec, method, sameDocument);
      reportTitle();
    },
    onStateChange(target, prog, request, flags) {
      if (comparable && target === browser && flags & wp.STATE_IS_DOCUMENT) {
        const id = prog?.browsingContext?.id;
        if (id && flags & wp.STATE_START) leaving.add(id);
        else if (id && flags & wp.STATE_STOP) leaving.delete(id);
      }
      if (
        target !== browser ||
        !prog?.isTopLevel ||
        !(flags & wp.STATE_IS_NETWORK)
      )
        return;
      if (flags & wp.STATE_START) {
        media?.cancel();
        view.forms?.stop();
        input.loadStarted();
        dialogs?.navigate();
        uploads?.cancel();
        loading = true;
        loadStatus();
      } else if (flags & wp.STATE_STOP) {
        loading = false;
        view.forms?.settled();
        view.rescale();
        reportTitle();
        view.wake();
        loadStatus();
      }
    },
  };
  gBrowser.addTabsProgressListener(progress);
  gBrowser.tabContainer.addEventListener("TabAttrModified", reportTitle);
  setInterval(() => {
    if (closed || Services.startup.shuttingDown) return;
    reportTitle();
    files?.check();
  }, 250);

  browser.addEventListener("oop-browser-crashed", (event) => {
    if (event.isTrusted && event.isTopFrame) quit();
  });

  // Check a document through its existing privileged actor. If navigation
  // replaces it, only a new request can certify the live document. Keep at
  // most one outstanding query per window, even during a very long stall.
  let pulsing;
  async function pulse({ id, document, renderer }) {
    const source = browser.browsingContext?.currentWindowGlobal;
    if (!document || !source || !web(source.documentURI?.spec)) {
      emit({ Pulse: id });
      return;
    }
    if (pulsing === source) return;
    pulsing = source;
    try {
      if (
        (await source.getActor("Mellow").sendQuery("Pulse")) === true &&
        source === browser.browsingContext?.currentWindowGlobal
      ) {
        // Only chrome can ask for this. A page actor never supplies a
        // process identifier. The shell still verifies OS ownership.
        if (renderer === true) {
          const pid = source.osPid;
          if (attached && Number.isInteger(pid) && pid > 0 && pid <= 0xffffffff)
            emit({ RendererProcess: pid });
        } else emit({ Pulse: id });
      }
    } catch {
      // The next pulse will target the replacement window.
    } finally {
      if (pulsing === source) pulsing = null;
    }
  }

  // A linked pane answers questions about its controls. This process gives
  // each frame a number, looks up which document it holds and asks only
  // that one. Input that follows from an answer needs all of its documents.
  const numbers = new Map();
  const contexts = new Map();
  const answers = new Map();
  // Loads that can replace the document in a frame at any moment.
  const leaving = new Set();

  function numbered(context) {
    let number = numbers.get(context);
    if (!number) {
      number = numbers.size + 1;
      numbers.set(context, number);
      contexts.set(number, context);
    }
    return number;
  }

  function pathOf(probe) {
    const page = browser.browsingContext;
    const path = [];
    for (const id of [page?.id, ...(probe.frame ?? []).map((frame) => contexts.get(frame.id))]) {
      const context = id && BrowsingContext.get(id);
      const source = context?.currentWindowGlobal;
      if (!source || context.top !== page || leaving.has(id)) return null;
      path.push({ id, source: source.innerWindowId });
    }
    return path;
  }

  const standing = (path) =>
    path.every(
      ({ id, source }) =>
        !leaving.has(id) &&
        BrowsingContext.get(id)?.currentWindowGlobal?.innerWindowId === source,
    );

  // A frame that its parent wrote has no address, and no actor of its own.
  function actorFor(context) {
    for (let at = context; at; at = at.parent) {
      try {
        return at.currentWindowGlobal.getActor("Mellow");
      } catch {
        // The document around it can look inside.
      }
    }
    return null;
  }

  async function compareTarget(probe) {
    const source = browser.browsingContext?.currentWindowGlobal;
    const path = pathOf(probe);
    const valid = () =>
      !hidden &&
      comparable &&
      view.active === browser &&
      source &&
      path &&
      source === browser.browsingContext?.currentWindowGlobal &&
      web(source.documentURI?.spec) &&
      standing(path);
    let response = null;
    try {
      if (valid()) {
        const context = BrowsingContext.get(path.at(-1).id);
        response = await actorFor(context)?.sendQuery("ComparisonTarget", {
          probe,
          context: context.id,
        });
      }
    } catch {
      // Navigation or a closed frame invalidates this exact question.
    }
    if (closed) return;
    let reply = response?.reply;
    if (reply?.frame) {
      const frame = response.frame && BrowsingContext.get(response.frame);
      if (frame?.parent?.id === path.at(-1).id) reply.frame.id = numbered(frame.id);
      else reply = null;
    }
    if (reply?.id !== probe.id || !valid())
      reply = { id: probe.id, result: { Err: "Page" } };
    else {
      answers.set(probe.id, path);
      if (answers.size > 256) answers.delete(answers.keys().next().value);
    }
    emit({ Compared: reply });
  }

  // Without an argument, only see if the documents are still there. With
  // one, that has to be the document that was asked.
  function holds(answer, context) {
    const path = answers.get(answer);
    return (
      !hidden &&
      comparable &&
      view.active === browser &&
      !!path &&
      standing(path) &&
      (!context || path.at(-1).id === context.id)
    );
  }

  function control(data) {
    if (typeof data.privateForms === "function") {
      data.privateForms(view.forms.receive);
    } else if (data === "Close") {
      view.forms.stop();
      find.reset();
      uploads?.cancel();
      quit();
    } else if (data.Pulse) {
      pulse(data.Pulse);
    } else if (data.Capture) {
      media?.command(data.Capture);
    } else if (data.Upload) {
      uploads?.answer(data.Upload);
    } else if (data.Dialog) {
      dialogs?.answer(data.Dialog);
    } else if (data.Download) {
      files?.answer(data.Download);
    } else if (data.Inspector) {
      view.forms.inspect();
      input.cancel();
      media?.cancel();
      tools.command(data.Inspector);
    } else if (data.Input) {
      if (data.Input.Resize) view.resize(data.Input.Resize);
      else input.pointer(data.Input);
    } else if (typeof data.Freeze === "boolean") {
      if (data.Freeze) {
        view.forms.stop();
        input.cancel();
        reader.subscribe(0);
      }
      dialogs?.freeze(data.Freeze);
      files?.freeze(data.Freeze);
      uploads?.freeze(data.Freeze);
      tools.suspend(data.Freeze);
      view.suspend(data.Freeze);
      view.active.docShellIsActive = !data.Freeze;
      hidden = data.Freeze;
      if (hidden) {
        media?.cancel();
        exitFullscreen();
      }
      applySound();
    } else if (data.Bound) {
      const { answer, steps } = data.Bound;
      view.wake();
      input.bound(
        steps,
        (context) => holds(answer, context),
        () => emit({ Dropped: answer }),
      );
    } else if (data.SignIn) {
      if (hidden) emit("InputInterrupted");
      else {
        view.wake();
        input.web({ SignIn: data.SignIn });
      }
    } else if (data.Web) {
      let action = data.Web;
      if (typeof action.Focus === "boolean") view.forms.focus(action.Focus);
      if (Number.isInteger(action.Accessibility)) {
        if (!hidden) reader.subscribe(action.Accessibility);
        return;
      }
      if (action.Assist) {
        if (!hidden) reader.assist(action.Assist);
        return;
      }
      if (action.Compare) {
        const probe = action.Compare;
        input.ask(
          () => compareTarget(probe),
          () => emit({ Compared: { id: probe.id, result: { Err: "Page" } } }),
        );
        return;
      }
      if (action === "ExitFullscreen") {
        exitFullscreen();
        return;
      }
      if (typeof action.Mute === "boolean") {
        muted = action.Mute;
        applySound();
        return;
      }
      view.wake(action.Key?.down === true);
      if (typeof action.Paste === "string") {
        // The text bridge cannot issue a native paste event with the
        // toolbox’s clipboard protections. Never retype it as a command.
        if (tools.focused) return;
        action = { Text: action.Paste };
      }
      if (action.OpenStopped && web(action.OpenStopped)) {
        const url = action.OpenStopped;
        protection.openStopped(url).then(allowed => {
          if (allowed && !closed) control({ Web: { Load: url } });
          else emit("Refused");
        }).catch(quit);
        return;
      }
      if (
        action.Load ||
        action.Reload ||
        action === "Back" ||
        action === "Forward"
      ) {
        view.forms.stop();
        media?.cancel();
        input.cancel();
        dialogs?.navigate();
        uploads?.cancel();
      }
      if (action.Load && web(action.Load)) {
        // Like Firefox's tab drop handler, count a navigation requested by
        // browser chrome for Back. This only marks the existing history
        // entry. The destination still loads with a null principal.
        const entry = browser.browsingContext.activeSessionHistoryEntry;
        if (entry && current && browser.currentURI?.spec === current)
          entry.hasUserInteraction = true;
        browser.focus();
        browser.loadURI(Services.io.newURI(action.Load), {
          triggeringPrincipal:
            Services.scriptSecurityManager.createNullPrincipal({}),
        });
      } else if (action === "Back" && browser.canGoBack) browser.goBack();
      else if (action === "Forward" && browser.canGoForward)
        browser.goForward();
      else if (action === "Stop") browser.stop();
      else if (action.Reload) {
        if (action.Reload.fresh)
          browser.reloadWithFlags(Ci.nsIWebNavigation.LOAD_FLAGS_BYPASS_CACHE);
        else browser.reload();
      } else if (action.Zoom) view.zoom(action.Zoom);
      else if (action.Find) find(action.Find);
      else input.web(action);
    }
  }

  control.ready = protection.ready;
  return control;
}

function listenForCommands(control) {
  const maxCommand = 257 * 1024; // mellow_surface::MAX_COMMAND, including newline
  let pending = "", length = 0, frame;
  function receive(data) {
    const bytes = new Uint8Array(data);
    try {
      let start = 0;
      while (!closed && start < bytes.length) {
        if (frame || (!length && bytes[start] === 0x4d)) {
          frame ??= formPacket(control);
          start += frame.read(bytes.subarray(start));
          if (frame.done) frame = null;
          continue;
        }
        const end = bytes.indexOf(10, start);
        const segment = bytes.subarray(start, end < 0 ? bytes.length : end);
        length += segment.length;
        if (length >= maxCommand) throw new Error("Command too large.");
        pending += decode.decode(segment, { stream: end < 0 });
        if (end < 0) return;
        length = 0;
        const message = JSON.parse(pending);
        pending = "";
        start = end + 1;
        if (message.ColorScheme !== undefined) applyColorScheme(message.ColorScheme);
        else control(message);
      }
    } finally {
      bytes.fill(0);
    }
  }
  discardCommands = () => frame?.clear();
  socket.ondata = (event) => {
    try {
      receive(event.data);
    } catch (error) {
      quit(error);
    }
  };
  try {
    for (const data of deferred) receive(data);
  } finally {
    for (const data of deferred.splice(0)) new Uint8Array(data).fill(0);
  }
}

// Wait for both the extension and its network filters before issuing the
// first web request. The host can terminate an unresponsive startup.
const deferred = [];
let queuedBytes = 0;
discardCommands = () => {
  for (const data of deferred.splice(0)) new Uint8Array(data).fill(0);
};
socket.ondata = (event) => {
  queuedBytes += event.data.byteLength;
  deferred.push(event.data);
  if (queuedBytes > (manager ? 1024 * 1024 : 512 * 1024))
    return quit(new Error("Browser startup queue is full."));
};
