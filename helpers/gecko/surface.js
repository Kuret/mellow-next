// The browser already has a remote, sandboxed browsing context. Ask its
// window global to composite the viewport including cross-process frames.
// Never schedule a second capture while the previous one is in flight.
function makeSurface() {
  // Exclude the kiosk toolbar's hide animation from the remote viewport.
  // Its negative margins are measured in the previous monitor's pixels.
  document.documentElement.style.setProperty("min-width", "0", "important");
  document.documentElement.style.setProperty("min-height", "0", "important");
  const patched = env.get("MELLOW_HEADLESS_COMPOSITOR") === "1";
  const direct =
    !nativeWayland && (patched || env.get("MELLOW_HEADLESS_SNAPSHOT") !== "1");
  if (nativeWayland || direct) {
    for (const id of ["navigator-toolbox", "titlebar", "statuspanel"]) {
      document
        .getElementById(id)
        ?.style.setProperty("visibility", "hidden", "important");
    }
  }
  let active = browser;
  let toolbox = null;
  let extensionOrigin = "";
  function prepare() {
    for (const [key, value] of Object.entries({
      position: "fixed",
      inset: "0",
      width: "100vw",
      height:
        toolbox && active === browser
          ? "calc(100vh - var(--mellow-developer-height))"
          : "100vh",
      margin: "0",
      "min-width": "0",
      "min-height": "0",
    }))
      active.style.setProperty(key, value, "important");
  }
  prepare();
  // A select popup has a window of its own. The page draws nothing for it.
  const menu = dropdown(() => {
    wake();
    invalidate();
  });
  const canvas = document.createElementNS(
    "http://www.w3.org/1999/xhtml",
    "canvas",
  );
  const ctx = canvas.getContext("2d", {
    willReadFrequently: true,
    alpha: false,
  });
  const frames = direct
    ? compositorFrames(menu, canvas, ctx, attached?.textures, patched)
    : null;
  const readsBack = frames && !patched;
  let generation = 0;
  let width = 0;
  let height = 0;
  let density = 1;
  let frozen = false;
  let busy = false;
  let timer = 0;
  let due = 0;
  let invalid = false;
  let previous;
  let activeUntil = 0;
  // A page announces its paints. Scrolling, a video or an animation can also
  // move in the compositor alone. Follow such movement while it lasts.
  let movingUntil = 0;
  // Otherwise only ask if the compositor drew anything, less and less often.
  const pauses = [24, 24, 48, 100, 250, 500, 1000, 2000];
  let quiet = 0;
  // Reading back makes the compositor draw as well. Let that pass first.
  let settle = 24;
  let settled = false;
  // A page's own last image can land in that same moment. Look once more.
  let confirm = 0;
  // The window has no image of this page, for instance after a tab switch.
  let missing = true;
  let touchedAt = 0;
  let rest = 0;
  let planned = 0;
  let last = 0;
  let failures = 0;
  // Match a validated viewport to the document without retaining the
  // WindowGlobalParent and its network channel between draws.
  let observedWindowId = null;
  let presentedWindowId = null;
  let presentedGeneration = -1;
  let zoom = 1;
  let requested = 1;
  // layout.css.devPixelsPerPx is process-wide. In a shared process use
  // a separate chrome scale for each window and compose it with page zoom.
  // Gecko rounds CSS pixels to whole app units at both stages.
  function rescale() {
    if (!attached || closed || !active.browsingContext) return;
    const units = Math.round(60 / density);
    const target = active === browser ? requested : 1;
    const ratio = 60 / Math.max(1, Math.round(Math.fround(units / target)));
    zoom = ratio / (60 / units);
    if (Math.abs(active.fullZoom - ratio) > 0.0001) {
      observedWindowId = null;
      active.browsingContext.fullZoom = ratio;
      wake();
    }
  }
  if (attached) window.addEventListener("FullZoomChange", rescale, true);
  function setSize() {
    if (frames) frames.resize(width, height, density);
    else if (!nativeWayland) window.resizeTo(width, height);
  }
  let attempts = 0;
  async function ready(source) {
    rescale();
    if (source.innerWindowId === observedWindowId) return true;
    const rect = active.getBoundingClientRect();
    const viewportWidth = frames
      ? Math.round(width * density) / window.devicePixelRatio
      : width;
    const viewportHeight = frames
      ? Math.round(height * density) / window.devicePixelRatio
      : height;
    const pageHeight =
      viewportHeight - (toolbox?.getBoundingClientRect().height || 0);
    if (
      Math.abs(rect.width - viewportWidth) > 1 ||
      Math.abs(rect.height - pageHeight) > 1 ||
      Math.abs(window.devicePixelRatio - 60 / Math.round(60 / density)) > 0.01
    ) {
      setSize();
      return false;
    }
    // Gecko works in whole app units (60 per CSS pixel). A requested 110%
    // zoom at 1x is actually 60/55. Use the committed scale for both axes.
    const units = Math.round(60 / window.devicePixelRatio);
    const target =
      60 /
      Math.max(
        1,
        Math.round(Math.fround((attached ? 60 : units) / active.fullZoom)),
      );
    zoom = target / window.devicePixelRatio;
    if (active !== browser) return true;
    // The chrome layout can be correct while an inactive child still
    // reports the previous viewport. Flush its dimensions before capture.
    document.synchronouslyUpdateRemoteBrowserDimensions(true);
    const [w, h, ratio, unpainted] = await source
      .getActor("Mellow")
      .sendQuery("Viewport");
    // Gecko holds back a new document until it has its first styles. A
    // capture ignores that and would show a dark page as white.
    if (unpainted) return null;
    if (Math.abs(ratio - target) >= 0.01) return false;
    // The privileged viewport values are fractional. A snapshot of
    // 720.8 CSS pixels is fine for 721 at 125%, but stale for 720.
    if (!frames && zoom === 1 && !toolbox)
      return Math.round(w) === width && Math.round(h) === height;
    return (
      Math.abs(w * zoom - viewportWidth) <= Math.max(1, zoom) &&
      Math.abs(h * zoom - pageHeight) <= Math.max(1, zoom)
    );
  }
  function current(source, revision) {
    return (
      !closed &&
      !frozen &&
      generation === revision &&
      source === active.browsingContext?.currentWindowGlobal
    );
  }
  // A page that leaves while we ask it moves to the history cache with its
  // timers stopped, and never answers. Notice that the page has changed.
  async function repainted(source, revision, question) {
    const reply = source
      .getActor("Mellow")
      .sendQuery(question)
      .then(
        (painted) => ({ painted }),
        () => ({ painted: false }),
      );
    for (let i = 0; i < 40; ++i) {
      const answer = await Promise.race([reply, pause(30)]);
      if (answer) return answer.painted;
      if (!current(source, revision)) break;
    }
    return false;
  }
  // GTK resizes the window independently of the content process. A
  // correctly sized Wayland buffer can still contain the previous layout.
  // Never wait on the input channel, or trust a page to supply the ticket.
  async function reportPaint(ticket, revision) {
    for (let attempt = 0; attempt < 40; ++attempt) {
      if (closed || frozen || generation !== revision) return;
      const source = active.browsingContext?.currentWindowGlobal;
      if (source && active === browser && web(active.currentURI?.spec)) {
        if (await ready(source)) {
          if (closed || frozen || generation !== revision) return;
          const painted = await source.getActor("Mellow").sendQuery("Painted");
          if (painted && current(source, revision)) {
            const packet = new DataView(new ArrayBuffer(8));
            packet.setUint32(0, 0x4d4c5231); // MLR1
            packet.setUint32(4, ticket, true);
            transmit(packet.buffer);
          }
          return;
        }
      }
      await pause(16);
    }
  }
  function schedule(ms) {
    if (nativeWayland || busy || frozen || !width || closed) return;
    const deadline = Date.now() + ms;
    if (timer && due <= deadline) return;
    if (timer) clearTimeout(timer);
    due = deadline;
    timer = setTimeout(draw, ms);
  }
  function invalidate() {
    invalid = true;
    // A compositor frame is ready at once. A snapshot has to be painted.
    // A view that leaves room for others keeps doing so while it moves.
    const wait = frames ? Math.max(8, rest) : 18;
    schedule(Math.max(0, last + wait - Date.now()));
  }
  function wake(scrolls = false) {
    activeUntil = Date.now() + 110;
    // No need to ask if this will move something.
    if (scrolls) movingUntil = activeUntil;
    touchedAt = Date.now();
    quiet = 0;
    settle = 24;
    rest = 0;
    if (readsBack) {
      // Reading back blocks the thread that still has to deliver this
      // input. The page reports its paint. This only catches the changes
      // it never hears about, such as a scroll in the compositor.
      schedule(Math.max(0, last + 16 - Date.now(), 12));
      return;
    }
    invalidate();
  }
  async function draw() {
    timer = 0;
    if (closed || frozen || busy) return;
    // All views share one socket. With several on screen, one frame on its
    // way may belong to another view and is no reason to wait.
    const queued =
      readsBack && attached?.crowded() ? width * height * density * density * 4 : 0;
    if (socket.bufferedAmount > queued) {
      // Half of all frames are still on their way at the next tick. Look
      // again soon. A longer wait here would skip every other frame.
      planned ||= due;
      schedule(3);
      return;
    }
    const before = generation;
    const requestedPaint = invalid;
    const source = active.browsingContext?.currentWindowGlobal;
    const url = active.currentURI?.spec;
    const allowed =
      active === browser
        ? web(url)
        : url?.startsWith(extensionOrigin) &&
          source?.documentURI?.spec?.startsWith(extensionOrigin);
    if (!source || !allowed) {
      // A new address wakes this up as well.
      schedule(Math.max(100, pauses[quiet]));
      if (quiet < pauses.length - 1) ++quiet;
      return;
    }
    if (
      readsBack &&
      !invalid &&
      !missing &&
      observedWindowId === source.innerWindowId &&
      Date.now() >= movingUntil &&
      !(confirm && Date.now() >= confirm)
    ) {
      const moved = frames.moved();
      if (!moved || !settled) {
        settled = true;
        // Nobody announces the paints of an extension or the page tools.
        const longest = active === browser && !toolbox ? 2000 : 250;
        const wait =
          activeUntil > Date.now() ? 16 : Math.min(longest, pauses[quiet]);
        if (quiet < pauses.length - 1) ++quiet;
        schedule(confirm ? Math.min(wait, confirm - Date.now()) : wait);
        return;
      }
    }
    busy = true;
    invalid = false;
    const started = Date.now();
    const confirming = confirm && started >= confirm;
    let changed = false;
    // Keep the beat after a late start, for instance behind another view
    // or a frame that was still on its way.
    last = readsBack ? Math.max(planned || due, started - 12) : started;
    planned = 0;
    let snapshot;
    try {
      // Only a viewport change on the same document may reuse the
      // compositor's last buffer. A late capture can outlive a navigation.
      const repeat =
        presentedWindowId === source.innerWindowId &&
        presentedGeneration !== before;
      if (observedWindowId !== source.innerWindowId) {
        let matched = await ready(source);
        if (!current(source, before)) return;
        // The compositor can still hold the previous page's last image. Ask
        // the new page for a paint of its own before reading back.
        if (matched && (repeat || readsBack) && active === browser) {
          // A zoom can keep the pixel dimensions. Wait for content to
          // finish painting unless a local debugger has paused the page.
          const question = repeat || !readsBack ? "Painted" : "Flushed";
          const painted = await repainted(source, before, question);
          if (!current(source, before)) return;
          matched = painted || !!toolbox;
        }
        if (matched === null) {
          activeUntil = Date.now() + 100;
          return;
        }
        if (!matched) {
          if (++attempts > 40) throw new Error("Gecko viewport out of sync.");
          activeUntil = Date.now() + 100;
          return;
        }
        attempts = 0;
        previous = null;
        frames?.reset();
        missing = true;
        activeUntil = Date.now() + 110;
        observedWindowId = source.innerWindowId;
      }
      if (toolbox) {
        // Only while the tab's genuine local toolbox is present, paint the
        // chrome compositor so both the frame and the highlighter are visible.
        const owner = toolbox.browsingContext?.currentWindowGlobal;
        if (
          active !== browser ||
          !owner ||
          toolbox.currentURI?.spec !== "about:devtools-toolbox" ||
          owner.documentURI?.spec !== "about:devtools-toolbox"
        )
          throw new Error("Missing local toolbox.");
      }
      if (frames) {
        changed = frames.draw(
          width,
          height,
          density,
          requestedPaint,
          repeat,
        );
        if (changed) {
          presentedWindowId = source.innerWindowId;
          presentedGeneration = before;
          failures = 0;
          // A video can take a tenth of a second between two frames.
          if (patched) activeUntil = Date.now() + 110;
          else if ((!requestedPaint && !missing) || Date.now() < movingUntil)
            movingUntil = Date.now() + 110;
          missing = false;
        }
        return;
      }
      if (toolbox) {
        snapshot =
          await window.browsingContext.currentWindowGlobal.drawSnapshot(
            new DOMRect(0, 0, width, height),
            density,
            "#fff",
            { drawView: true },
          );
      } else
        snapshot = await source.drawSnapshot(
          new DOMRect(0, 0, Math.ceil(width / zoom), Math.ceil(height / zoom)),
          density * zoom,
          "#ffffff",
          { drawView: true },
        );
      if (!current(source, before)) return;
      // drawSnapshot rounds out in CSS pixels. Crop any excess physical
      // pixels without scaling text or shifting the hit targets.
      const columns = Math.min(Math.round(width * density), snapshot.width);
      const rows = Math.min(Math.round(height * density), snapshot.height);
      if (canvas.width !== columns) canvas.width = columns;
      if (canvas.height !== rows) canvas.height = rows;
      ctx.drawImage(snapshot, 0, 0);
      menu.paint(ctx, density);
      const data = ctx.getImageData(0, 0, canvas.width, canvas.height).data;
      // RGBA to little-endian ARGB, matching the offscreen Chromium adapter.
      // A mouse move or an invalidated subframe need not change a pixel.
      // Compare whole pixels to avoid another IPC transfer and GPU upload.
      const pixels = new Uint32Array(data.buffer);
      changed = !previous || previous.length !== pixels.length;
      for (let i = 0; i < pixels.length; ++i) {
        const color = pixels[i];
        pixels[i] =
          (color & 0xff00ff00) | ((color >> 16) & 255) | ((color & 255) << 16);
        if (!changed && previous[i] !== pixels[i]) changed = true;
      }
      failures = 0;
      if (!changed) return;
      // Canvas and video can change without another DOM paint notification.
      // Continue while pixels are changing, then return to the idle interval.
      activeUntil = Date.now() + 110;
      previous = pixels;
      sendFrame(canvas.width, canvas.height, data.buffer);
    } catch (error) {
      if (++failures > 25) quit(error);
    } finally {
      snapshot?.close();
      busy = false;
      // All views share this thread. One that nobody touches leaves room
      // for the others on screen.
      rest =
        readsBack && Date.now() - touchedAt > 200 && attached?.crowded()
          ? 3 * (Date.now() - started)
          : 0;
      // Offscreen Gecko reports content paints via the window actor. A
      // slower fallback catches changes with no event, including add-on UI.
      if (readsBack) {
        settled = false;
        quiet = 0;
        // Longer than a caret takes to blink, which starts this over.
        confirm = changed || !confirming ? Date.now() + 700 : 0;
        // Something draws without a visible change, far down the page for
        // instance. Ask again later each time.
        settle = changed || requestedPaint ? 24 : Math.min(2000, settle * 2);
        const follow =
          Date.now() < movingUntil ||
          invalid ||
          missing ||
          observedWindowId !== source.innerWindowId;
        schedule(
          follow
            ? Math.max(2, last + Math.max(16, rest) - Date.now())
            : settle,
        );
      } else {
        const interval = frames
          ? invalid || activeUntil > Date.now()
            ? 16
            : 220
          : invalid
            ? 18
            : activeUntil > Date.now()
              ? 28
              : active === browser && !toolbox
                ? 1400
                : 240;
        schedule(Math.max(5, last + interval - Date.now()));
      }
    }
  }
  return {
    // A snapshot shows only what the page's own thread knows.
    composited: nativeWayland || !!frames,
    wake,
    invalidate,
    menu,
    get toolbox() {
      return toolbox;
    },
    rescale,
    contentPoint(...at) {
      return this.point(...at).map(
        (v) => v / (attached ? zoom : browser.fullZoom),
      );
    },
    toolsHeight(height) {
      if (!toolbox) return;
      document.documentElement.style.setProperty(
        "--mellow-developer-height",
        "clamp(min(120px, 45vh), " +
          Math.round(height) +
          "px, max(45vh, calc(100vh - 96px)))",
      );
      ++generation;
      observedWindowId = null;
      attempts = 0;
      wake();
    },
    tools(frame, restore = false) {
      menu.hide();
      if (toolbox)
        toolbox.style.setProperty("visibility", "hidden", "important");
      toolbox = frame;
      if (frame) {
        if (!restore)
          document.documentElement.style.setProperty(
            "--mellow-developer-height",
            "min(45vh, 390px)",
          );
        for (const [k, v] of Object.entries({
          visibility: "visible",
          position: "fixed",
          bottom: "0",
          left: "0",
          width: "100vw",
          height: "var(--mellow-developer-height)",
          "min-height": "0",
          "min-width": "0",
          "z-index": "77",
        }))
          frame.style.setProperty(k, v, "important");
      }
      prepare();
      attempts = 0;
      ++generation;
      observedWindowId = null;
      wake();
    },
    compositionBounds(rect) {
      if (!rect || !width || !height || active !== browser || frozen)
        return null;
      // QueryContentEvent returns physical pixels relative to the widget.
      const place = (value, min, max) =>
        Math.min(max, Math.max(min, Math.round(value / density)));
      if (
        ![rect.x, rect.y, rect.height].every(Number.isFinite) ||
        rect.height <= 0
      )
        return null;
      return {
        x: place(rect.x, 0, width - 1),
        y: place(rect.y, 0, height - 1),
        height: place(rect.height, 1, height),
      };
    },
    point(x, y) {
      // The widget owns a whole number of physical pixels. Gecko's nearest
      // app-unit density can differ from the compositor's fractional scale.
      if ((!nativeWayland && !frames) || !width || !height) return [x, y];
      const rect = active.getBoundingClientRect();
      return [
        (x * rect.width) / width,
        (y * (toolbox ? window.innerHeight : rect.height)) / height,
      ];
    },
    get origin() {
      return extensionOrigin;
    },
    get active() {
      return active;
    },
    show(next, origin = "") {
      menu.hide();
      ++generation;
      observedWindowId = null;
      active = next;
      extensionOrigin = origin;
      attempts = 0;
      zoom = active.fullZoom;
      rescale();
      prepare();
      wake();
    },
    zoom(percent) {
      menu.hide();
      ++generation;
      observedWindowId = null;
      attempts = 0;
      requested = percent / 100;
      if (attached) rescale();
      else {
        browser.fullZoom = requested;
        zoom = browser.fullZoom;
      }
      wake();
    },
    resize(size) {
      menu.hide();
      const ratio = size.scale / 1024;
      if (
        size.width < 160 ||
        size.height < 120 ||
        ratio < 1 ||
        ratio > 4 ||
        size.width * ratio > 4096 ||
        size.height * ratio > 2560
      ) {
        throw new Error("Invalid viewport size.");
      }
      ++generation;
      observedWindowId = null;
      attempts = 0;
      width = size.width;
      height = size.height;
      // Measured in device pixels, like the height of the area's own font.
      const line = Math.round(LINE * ratio);
      const pref = "mousewheel.min_line_scroll_amount";
      if (Services.prefs.getIntPref(pref, 0) !== line)
        Services.prefs.setIntPref(pref, line);
      if (ratio !== density) {
        density = ratio;
        if (attached) {
          window.browsingContext.fullZoom = 60 / Math.round(60 / density);
          rescale();
        } else {
          Services.prefs.setStringPref(
            "layout.css.devPixelsPerPx",
            String(density),
          );
        }
      }
      setSize();
      if (nativeWayland && size.resizeTicket)
        reportPaint(size.resizeTicket, generation).catch(logFailure);
      wake();
    },
    suspend(value) {
      menu.hide();
      ++generation;
      previous = null;
      frames?.reset();
      missing = true;
      frozen = value;
      if (!value) wake();
    },
  };
}
