// Only the chrome window in a source build has access to its completed
// WebRender frames. This consumes one bounded slot, with no pending queue.
function compositorFrames(menu, canvas, ctx) {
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
      const frame = utils.takeMellowFrame(
        columns,
        rows,
        repeat || paint !== overlaid || (paint && invalidated),
      );
      if (!frame) return false;
      if (frame.byteLength !== columns * rows * 4)
        throw new Error("Invalid Gecko compositor frame.");
      repeat = false;
      overlaid = paint;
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
