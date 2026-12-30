// Gecko's navigation delegate omits the HTTP method. Answer only for the
// calling top frame, never export a URL, cookie, request body or page text.
"use strict";
const current = new Map();
const filter = {urls: ["http://*/*", "https://*/*"], types: ["main_frame"]};
const base = url => url.split("#", 1)[0];

// Request IDs survive redirects. Keep non-GET evidence even if a different
// navigation starts (or fails) before the redirected GET reaches this tab.
const local = new Map();
const committed = new Map();
browser.webNavigation.onCommitted.addListener(details => {
  const {tabId, frameId, documentId, url, transitionType, transitionQualifiers} = details;
  if (frameId !== 0 || tabId < 0) return;
  committed.delete(tabId);
  if (!documentId || !/^https?:/.test(url)) return;
  const redirectedForm = transitionType === "form_submit" &&
    transitionQualifiers?.includes("server_redirect");
  committed.set(tabId, {documentId, target: base(url), redirectedForm});
});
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
  committed.delete(id);
  local.delete(id);
});
// document_start can run before the last redirect and response callbacks.
// Wait only for this request, and let just one document claim its result.
async function verified(tab, documentId, url) {
  let id;
  let observed = false;
  for (const delay of [0, 20, 80, 200]) {
    if (delay) await new Promise(resolve => setTimeout(resolve, delay));
    const doc = committed.get(tab);
    if (doc?.documentId !== documentId) {
      if (observed) return false;
      continue;
    }
    observed = true;
    if (doc.target !== base(url) || doc.redirectedForm) return false;
    const entry = current.get(tab);
    if (id && entry?.id !== id) return false;
    if (!entry || (entry.documentId && entry.documentId !== documentId)) continue;
    id = entry.id;
    if (!entry.safe) continue;
    if (entry.target !== doc.target) return false;
    entry.documentId ??= documentId;
    return entry.documentId === documentId;
  }
  return false;
}
browser.runtime.onMessage.addListener((message, sender) => {
  if (message !== "method" || sender.id !== browser.runtime.id ||
      !sender.tab || sender.tab.incognito || sender.frameId !== 0 ||
      typeof sender.url !== "string" || !sender.documentId) return;
  return verified(sender.tab.id, sender.documentId, sender.url);
});
