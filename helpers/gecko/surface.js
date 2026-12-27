// The browser already has a remote, sandboxed browsing context. Ask its
// window global to composite the viewport including cross-process frames.
// Never schedule a second capture while the previous one is in flight.
function makeSurface() {
  // Exclude the kiosk toolbar's hide animation from the remote viewport.
  // Its negative margins are measured in the previous monitor's pixels.
  document.documentElement.style.setProperty("min-width", "0", "important");
  document.documentElement.style.setProperty("min-height", "0", "important");
  if (nativeWayland) {
    for (const id of ["navigator-toolbox", "titlebar", "statuspanel"]) {
      document
        .getElementById(id)
        ?.style.setProperty("visibility", "hidden", "important");
    }
  }
  let active = browser;
  let extensionOrigin = "";
  function prepare() {
    for (const [key, value] of Object.entries({
      position: "fixed",
      inset: "0",
      width: "100vw",
      height: "100vh",
      margin: "0",
      "min-width": "0",
      "min-height": "0",
    }))
      active.style.setProperty(key, value, "important");
  }
  prepare();
  const menu = dropdown(wake);
  const canvas = document.createElementNS(
    "http://www.w3.org/1999/xhtml",
    "canvas",
  );
  const ctx = canvas.getContext("2d", {
    willReadFrequently: true,
    alpha: false,
  });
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
  let last = 0;
  let failures = 0;
  let observed;
  let zoom = 1;
  let attempts = 0;
  async function ready(source) {
    if (source === observed) return true;
    const rect = active.getBoundingClientRect();
    if (
      Math.abs(rect.width - width) > 1 ||
      Math.abs(rect.height - height) > 1 ||
      Math.abs(window.devicePixelRatio - 60 / Math.round(60 / density)) > 0.01
    ) {
      window.resizeTo(width, height);
      return false;
    }
    // Gecko works in whole app units (60 per CSS pixel). A requested 110%
    // zoom at 1x is actually 60/55. Use the committed scale for both axes.
    const units = Math.round(60 / window.devicePixelRatio);
    const target =
      60 / Math.max(1, Math.round(Math.fround(units / active.fullZoom)));
    zoom = target / window.devicePixelRatio;
    if (active !== browser) return true;
    const [w, h, ratio] = await source.getActor("Mellow").sendQuery("Viewport");
    return (
      Math.abs(w * zoom - width) <= Math.max(1, zoom) &&
      Math.abs(h * zoom - height) <= Math.max(1, zoom) &&
      Math.abs(ratio - target) < 0.01
    );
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
    schedule(Math.max(0, last + 18 - Date.now()));
  }
  function wake() {
    activeUntil = Date.now() + 110;
    invalidate();
  }
  async function draw() {
    timer = 0;
    if (closed || frozen || busy) return;
    if (socket.bufferedAmount > 0) {
      schedule(12);
      return;
    }
    const before = generation;
    const source = active.browsingContext?.currentWindowGlobal;
    const url = active.currentURI?.spec;
    const allowed =
      active === browser
        ? web(url)
        : url?.startsWith(extensionOrigin) &&
          source?.documentURI?.spec?.startsWith(extensionOrigin);
    if (!source || !allowed) {
      schedule(120);
      return;
    }
    busy = true;
    invalid = false;
    last = Date.now();
    let snapshot;
    try {
      if (observed !== source) {
        const matched = await ready(source);
        if (
          before !== generation ||
          source !== active.browsingContext?.currentWindowGlobal
        )
          return;
        if (!matched) {
          if (++attempts > 40) throw new Error("Gecko viewport out of sync.");
          activeUntil = Date.now() + 100;
          return;
        }
        attempts = 0;
        previous = null;
        observed = source;
      }
      snapshot = await source.drawSnapshot(
        new DOMRect(0, 0, Math.ceil(width / zoom), Math.ceil(height / zoom)),
        density * zoom,
        "#ffffff",
        { drawView: true },
      );
      if (
        closed ||
        frozen ||
        before !== generation ||
        source !== active.browsingContext?.currentWindowGlobal
      )
        return;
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
      let changed = !previous || previous.length !== pixels.length;
      for (let i = 0; i < pixels.length; ++i) {
        const color = pixels[i];
        pixels[i] =
          (color & 0xff00ff00) | ((color >> 16) & 255) | ((color & 255) << 16);
        if (!changed && previous[i] !== pixels[i]) changed = true;
      }
      failures = 0;
      if (!changed) return;
      previous = pixels;
      const header = new DataView(new ArrayBuffer(12));
      header.setUint32(0, 0x4d4c5731); // MLW1
      header.setUint32(4, canvas.width, true);
      header.setUint32(8, canvas.height, true);
      socket.send(header.buffer);
      socket.send(data.buffer);
    } catch (error) {
      if (++failures > 25) quit(error);
    } finally {
      snapshot?.close();
      busy = false;
      // Offscreen Gecko reports content paints via the window actor. A
      // slower fallback catches changes with no event, including add-on UI.
      const interval = invalid
        ? 18
        : activeUntil > Date.now()
          ? 28
          : active === browser
            ? 1400
            : 240;
      schedule(Math.max(5, last + interval - Date.now()));
    }
  }
  return {
    wake,
    invalidate,
    menu,
    point(x, y) {
      // The widget owns a whole number of physical pixels. Gecko's nearest
      // app-unit density can differ from the compositor's fractional scale.
      if (!nativeWayland || !width || !height) return [x, y];
      const rect = active.getBoundingClientRect();
      return [(x * rect.width) / width, (y * rect.height) / height];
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
      observed = null;
      active = next;
      extensionOrigin = origin;
      attempts = 0;
      zoom = active.fullZoom;
      prepare();
      wake();
    },
    zoom(percent) {
      menu.hide();
      ++generation;
      observed = null;
      attempts = 0;
      browser.fullZoom = percent / 100;
      zoom = browser.fullZoom;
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
      observed = null;
      attempts = 0;
      width = size.width;
      height = size.height;
      if (ratio !== density) {
        density = ratio;
        Services.prefs.setStringPref(
          "layout.css.devPixelsPerPx",
          String(density),
        );
      }
      if (!nativeWayland) window.resizeTo(width, height);
      wake();
    },
    suspend(value) {
      menu.hide();
      ++generation;
      previous = null;
      frozen = value;
      if (!value) wake();
    },
  };
}
