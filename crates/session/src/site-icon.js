// The visible main document can nominate one same-origin icon. Keep the
// request and decoding in the engine. Only the fixed raster leaves this world.
"use strict";
async function mellowIcon(isCurrentGet) {
  if (window !== window.top || document.hidden) return;
  const current = location.href;
  const page = new URL(current);
  page.hash = "";
  if (!["https:", "http:"].includes(page.protocol) || page.username || page.password) return;
  if (await isCurrentGet() !== true) return;
  let icon;
  for (const link of document.querySelectorAll('link[rel~="icon" i],link[rel~="apple-touch-icon" i]')) {
    if (!link.href || link.href.length > 8192 || /svg/i.test(link.type)) continue;
    let candidate;
    try {
      candidate = new URL(link.href);
    } catch {
      continue;
    }
    candidate.hash = "";
    if (candidate.origin !== page.origin || candidate.protocol !== page.protocol ||
        candidate.username || candidate.password || candidate.href === page.href || /\.svgz?$/i.test(candidate.pathname)) continue;
    icon = candidate;
    break;
  }
  if (!icon || document.hidden || location.href !== current) return;
  const response = await fetch(icon.href, {
    credentials: "omit", redirect: "error", referrerPolicy: "no-referrer",
    cache: "force-cache", signal: AbortSignal.timeout(3000),
  });
  const mime = response.headers.get("content-type")?.split(";")[0].trim();
  if (!response.ok || response.url !== icon.href ||
      !/^image\/(png|vnd\.microsoft\.icon|x-icon|jpeg|webp|gif)$/i.test(mime)) return;
  const chunks = [];
  let size = 0;
  const reader = response.body.getReader();
  while (true) {
    const {value, done} = await reader.read();
    if (done) break;
    size += value.byteLength;
    if (size > 196608) {
      await reader.cancel();
      return;
    }
    chunks.push(value);
  }
  if (!size) return;
  const side = 24;
  const bitmap = await createImageBitmap(new Blob(chunks, {type:mime}), {
    resizeWidth: side, resizeHeight: side, resizeQuality: "high",
  });
  try {
    if (bitmap.width !== side || bitmap.height !== side || document.hidden ||
        location.href !== current) return;
    const ctx = new OffscreenCanvas(side,side).getContext("2d");
    ctx.drawImage(bitmap,0,0);
    const pixels = ctx.getImageData(0,0,side,side).data;
    let bgra = "";
    for(let i=0; i<pixels.length; i+=4) {
      bgra += String.fromCharCode(pixels[i+2],pixels[i+1],pixels[i],pixels[i+3]);
    }
    return btoa(bgra);
  } finally {
    bitmap.close();
  }
}
