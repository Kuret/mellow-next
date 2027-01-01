// Read back what WebRender last drew for this window. Unlike drawSnapshot,
// this never asks a page to paint again, and it includes the scroll position
// and animations that only the compositor knows.
function readback(canvas, ctx) {
  let previous = null;
  // Without the caret flag Gecko leaves its compositor out and paints only
  // the chrome document, where the page is an empty box.
  const flags =
    ctx.DRAWWINDOW_DRAW_CARET |
    ctx.DRAWWINDOW_DRAW_VIEW |
    ctx.DRAWWINDOW_USE_WIDGET_LAYERS |
    ctx.DRAWWINDOW_DO_NOT_FLUSH;
  // A frame without a new pixel stays here. Two million pixels take a few
  // milliseconds, so look at a sample first. That settles a moving page.
  function differs(pixels) {
    for (const step of [61, 1])
      for (let i = 0; i < pixels.length; i += step)
        if (previous[i] !== pixels[i]) return true;
    return false;
  }
  const take = (columns, rows, repeat) => {
    if (canvas.width !== columns) canvas.width = columns;
    if (canvas.height !== rows) canvas.height = rows;
    const ratio = window.devicePixelRatio;
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    try {
      ctx.drawWindow(window, 0, 0, columns / ratio, rows / ratio, "#fff", flags);
    } finally {
      ctx.setTransform(1, 0, 0, 1, 0, 0);
    }
    const { buffer } = ctx.getImageData(0, 0, columns, rows).data;
    const pixels = new Uint32Array(buffer);
    if (!repeat && previous?.length === pixels.length && !differs(pixels))
      return null;
    previous = pixels;
    return buffer;
  };
  // A new page or a tab that comes back sends its first frame even if it
  // looks just like the last one.
  take.reset = () => {
    previous = null;
  };
  // Gecko counts the images its compositor really draws. Asking is a short
  // message. Reading an image copies all of it and makes the compositor draw
  // it a few more times, so never read just to find out.
  let since = null;
  take.moved = () => {
    const utils = window.windowUtils;
    const moved =
      since !== null && utils.stopFrameTimeRecording(since).length > 0;
    since = utils.startFrameTimeRecording();
    return moved;
  };
  return take;
}

// A source build keeps its completed WebRender frames in one bounded slot,
// with no pending queue. Any other build reads the compositor back.
function compositorFrames(menu, canvas, ctx, textures, patched) {
  const utils = window.windowUtils;
  if (patched && typeof utils.takeMellowFrame !== "function")
    throw new Error("Missing Gecko compositor support.");
  const take = patched
    ? utils.takeMellowFrame.bind(utils)
    : readback(canvas, ctx);
  const base = window.docShell.treeOwner.QueryInterface(Ci.nsIBaseWindow);
  let overlaid = false;
  function swizzle(pixels) {
    for (let i = 0; i < pixels.length; ++i) {
      const color = pixels[i];
      pixels[i] =
        (color & 0xff00ff00) | ((color >> 16) & 255) | ((color & 255) << 16);
    }
  }
  return {
    reset: () => take.reset?.(),
    moved: () => take.moved(),
    resize(width, height, density) {
      // nsIBaseWindow works in physical pixels. Chrome zoom rounds to
      // whole app units and can otherwise put the last column off screen.
      base.setSize(
        Math.round(width * density),
        Math.round(height * density),
        true,
      );
    },
    draw(width, height, density, invalidated, repeat = false) {
      const columns = Math.round(width * density);
      const rows = Math.round(height * density);
      const paint = menu.visible;
      const offer = !paint && textures ? textures.next() : 0;
      const frame = take(
        columns,
        rows,
        repeat || paint !== overlaid || (paint && invalidated),
        offer,
      );
      if (frame == null) return false;
      overlaid = paint;
      if (typeof frame === "number") {
        if (!offer) throw new Error("Unexpected shared texture.");
        transmit(textures.packet(offer, columns, rows, frame));
        return true;
      }
      if (frame.byteLength !== columns * rows * 4)
        throw new Error("Invalid Gecko compositor frame.");
      if (!paint) {
        sendFrame(columns, rows, frame, !patched);
        return true;
      }
      // A native select popup lives in its own widget. Composite only
      // that known menu. Ordinary frames need no canvas readback.
      if (canvas.width !== columns) canvas.width = columns;
      if (canvas.height !== rows) canvas.height = rows;
      if (patched) swizzle(new Uint32Array(frame));
      ctx.putImageData(
        new ImageData(new Uint8ClampedArray(frame), columns, rows),
        0,
        0,
      );
      menu.paint(ctx, window.devicePixelRatio);
      const { data } = ctx.getImageData(0, 0, columns, rows);
      if (patched) swizzle(new Uint32Array(data.buffer));
      sendFrame(columns, rows, data.buffer, !patched);
      return true;
    },
  };
}

// A canvas has red first. The window wants blue first and converts that on a
// thread of its own.
function sendFrame(width, height, pixels, canvas = false) {
  const header = new DataView(new ArrayBuffer(12));
  header.setUint32(0, canvas ? 0x4d4c5732 : 0x4d4c5731); // MLW2 or MLW1
  header.setUint32(4, width, true);
  header.setUint32(8, height, true);
  transmit(header.buffer, pixels);
}
// The coordinator owns one ordered sequence across all windows, including
// the ones that close before the shell finishes duplicating their handles.
function textureOffers(utils) {
  let sent = 0;
  let received = 0;
  const next = () => (sent < 0xffffffff && sent - received < 3 ? sent + 1 : 0);
  return {
    next,
    packet(id, width, height, handle) {
      if (
        !id ||
        id !== next() ||
        !Number.isInteger(handle) ||
        handle < 1 ||
        handle > 0x7fffffff
      )
        throw new Error("Invalid texture offer.");
      const header = new DataView(new ArrayBuffer(28));
      header.setUint32(0, 0x4d4c5431); // MLT1
      // The protocol uses two 64-bit fields. Both high words stay zero.
      header.setUint32(4, id, true);
      header.setUint32(12, width, true);
      header.setUint32(16, height, true);
      header.setUint32(20, handle, true);
      sent = id;
      return header.buffer;
    },
    received(through) {
      if (
        !Number.isInteger(through) ||
        through <= received ||
        through > sent ||
        !utils.acknowledgeMellowFrames(through)
      )
        throw new Error("Invalid texture receipt.");
      received = through;
    },
  };
}
