// Gecko's navigation delegate omits the HTTP method. Answer only for the
// calling top frame, never export a URL, cookie, request body or page text.
"use strict";
const current = new Map();
const filter = {urls: ["http://*/*", "https://*/*"], types: ["main_frame"]};
const base = url => url.split("#", 1)[0];

// Request IDs survive redirects. Keep non-GET evidence even if a different
// navigation starts (or fails) before the redirected GET reaches this tab.
const local = new Map();
const isTopRequest = request => request.tabId >= 0 && request.frameId === 0 &&
  !request.incognito && typeof request.requestId === "string";

browser.webRequest.onBeforeRequest.addListener(request => {
  if (!isTopRequest(request)) return;
  const {tabId, requestId, url, method} = request;
  current.delete(tabId);
  let denied = local.get(tabId);
  if (denied === null) return;
  if (method !== "GET") {
    denied ??= new Set();
    denied.add(requestId);
    // If a terminal event is lost repeatedly, fail closed for this tab.
    local.set(tabId, denied.size <= 64 ? denied : null);
    return;
  }
  if (denied?.has(requestId)) return;
  current.set(tabId, {id: requestId, target: base(url), safe: false});
}, filter);
browser.webRequest.onResponseStarted.addListener(request => {
  if (!isTopRequest(request)) return;
  const entry = current.get(request.tabId);
  if (entry?.id === request.requestId && request.method === "GET" &&
      entry.target === base(request.url)) entry.safe = true;
}, filter);
function finish(request) {
  if (!isTopRequest(request)) return;
  const denied = local.get(request.tabId);
  if (denied?.delete(request.requestId) && !denied.size) local.delete(request.tabId);
}
browser.webRequest.onCompleted.addListener(finish, filter);
browser.webRequest.onErrorOccurred.addListener(request => {
  finish(request);
  if (current.get(request.tabId)?.id === request.requestId) current.delete(request.tabId);
}, filter);
browser.tabs.onRemoved.addListener(id => {
  current.delete(id);
  local.delete(id);
});
browser.runtime.onMessage.addListener((message, sender) => {
  if (message !== "method" || sender.id !== browser.runtime.id ||
      !sender.tab || sender.tab.incognito || sender.frameId !== 0 ||
      typeof sender.url !== "string") return;
  const entry = current.get(sender.tab.id);
  return Promise.resolve(entry?.safe === true && entry.target === base(sender.url));
});
