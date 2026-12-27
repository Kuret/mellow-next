// GeckoView does not expose a tab favicon. Only the visible top document
// can nominate one same-origin icon. Keep the network and decoding in Gecko.
// The native bridge receives a fixed raster, never a URL or an encoded file.
"use strict";
(async () => {
  if (window !== window.top || document.hidden) return;
  const page = new URL(location.href);
  if (!["https:", "http:"].includes(page.protocol) || page.username || page.password) return;
  if (await browser.runtime.sendMessage("method") !== true) return;
  let icon;
  for (const link of document.querySelectorAll('link[rel~="icon" i],link[rel~="apple-touch-icon" i]')) {
    if (!link.href || link.href.length > 8192 || /svg/i.test(link.type)) continue;
    const candidate = new URL(link.href);
    if (candidate.origin !== page.origin || candidate.protocol !== page.protocol ||
        candidate.username || candidate.password || /\.svgz?$/i.test(candidate.pathname)) continue;
    icon = candidate;
    break;
  }
  if (!icon || document.hidden || location.href !== page.href) return;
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
        location.href !== page.href) return;
    const ctx = new OffscreenCanvas(side,side).getContext("2d");
    ctx.drawImage(bitmap,0,0);
    const pixels = ctx.getImageData(0,0,side,side).data;
    let bgra = "";
    for(let i=0; i<pixels.length; i+=4) {
      bgra += String.fromCharCode(pixels[i+2],pixels[i+1],pixels[i],pixels[i+3]);
    }
    await browser.runtime.sendNativeMessage("mellow_navigation", "icon:" + btoa(bgra));
  } finally {
    bitmap.close();
  }
})().catch(() => {});
