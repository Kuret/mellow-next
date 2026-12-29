"use strict";
(async () => {
  const bgra = await mellowIcon(() => browser.runtime.sendMessage("method"));
  if (bgra) await browser.runtime.sendNativeMessage("mellow_navigation", "icon:" + bgra);
})().catch(() => {});
