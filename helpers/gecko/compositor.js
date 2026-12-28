// Only the chrome window in a source build has access to its completed
// WebRender frames. This consumes one bounded slot, with no pending queue.
function compositorFrames(menu, canvas, ctx, textures) {
  const utils = window.windowUtils;
  if (typeof utils.takeMellowFrame !== "function")
    throw new Error("Missing Gecko compositor support.");
  const base = window.docShell.treeOwner.QueryInterface(Ci.nsIBaseWindow);
  let repeat = false;
  let overlaid = false;
  function swizzle(pixels) {
    for (let i = 0; i < pixels.length; ++i) {
      const color = pixels[i];
      pixels[i] =
        (color & 0xff00ff00) | ((color >> 16) & 255) | ((color & 255) << 16);
    }
  }
  return {
    resize(width, height, density) {
      // nsIBaseWindow works in physical pixels. Chrome zoom rounds to
      // whole app units and can otherwise put the last column off screen.
      base.setSize(
        Math.round(width * density),
        Math.round(height * density),
        true,
      );
    },
    restore() {
      repeat = true;
    },
    draw(width, height, density, invalidated) {
      const columns = Math.round(width * density);
      const rows = Math.round(height * density);
      const paint = menu.visible;
      const offer = !paint && textures ? textures.next() : 0;
      const frame = utils.takeMellowFrame(
        columns,
        rows,
        repeat || paint !== overlaid || (paint && invalidated),
        offer,
      );
      if (frame == null) return false;
      repeat = false;
      overlaid = paint;
      if (typeof frame === "number") {
        if (!offer) throw new Error("Unexpected shared texture.");
        transmit(textures.packet(offer, columns, rows, frame));
        return true;
      }
      if (frame.byteLength !== columns * rows * 4)
        throw new Error("Invalid Gecko compositor frame.");
      if (!paint) {
        sendFrame(columns, rows, frame);
        return true;
      }
      // A native select popup lives in its own widget. Composite only
      // that known menu. Ordinary frames need no canvas readback.
      if (canvas.width !== columns) canvas.width = columns;
      if (canvas.height !== rows) canvas.height = rows;
      swizzle(new Uint32Array(frame));
      ctx.putImageData(
        new ImageData(new Uint8ClampedArray(frame), columns, rows),
        0,
        0,
      );
      menu.paint(ctx, window.devicePixelRatio);
      const { data } = ctx.getImageData(0, 0, columns, rows);
      swizzle(new Uint32Array(data.buffer));
      sendFrame(columns, rows, data.buffer);
      return true;
    },
  };
}

function sendFrame(width, height, pixels) {
  const header = new DataView(new ArrayBuffer(12));
  header.setUint32(0, 0x4d4c5731); // MLW1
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
