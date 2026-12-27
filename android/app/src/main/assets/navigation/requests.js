// Gecko's navigation delegate omits the HTTP method. Answer only for the
// calling top frame, never export a URL, cookie, request body or page text.
"use strict";
const current = new Map();
const filter = {urls: ["http://*/*", "https://*/*"], types: ["main_frame"]};
const base = url => url.split("#", 1)[0];

browser.webRequest.onBeforeRequest.addListener(request => {
  const {tabId, requestId, url, method} = request;
  if (tabId < 0 || request.frameId !== 0 || request.incognito) return;
  const previous = current.get(tabId);
  const redirect = previous?.id === requestId;
  current.set(tabId, {
    id: requestId,
    target: base(url),
    safe: method === "GET" && (!redirect || previous.safe),
  });
}, filter);
browser.webRequest.onErrorOccurred.addListener(request => {
  if (current.get(request.tabId)?.id === request.requestId) current.delete(request.tabId);
}, filter);
browser.tabs.onRemoved.addListener(id => current.delete(id));
browser.runtime.onMessage.addListener((message, sender) => {
  if (message !== "method" || sender.id !== browser.runtime.id ||
      !sender.tab || sender.tab.incognito || sender.frameId !== 0 ||
      typeof sender.url !== "string") return;
  const entry = current.get(sender.tab.id);
  return Promise.resolve(entry?.safe === true && entry.target === base(sender.url));
});
