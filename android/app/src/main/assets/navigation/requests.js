// Gecko's navigation delegate omits the HTTP method. Answer only for the
// calling top frame, never export a URL, cookie, request body or page text.
"use strict";
const MAX_DENIED = 64;
const MAX_ENTRIES = 64;
const MAX_ENTRY_LENGTH = 128;
const tabs = new Map();
const filter = {urls: ["http://*/*", "https://*/*"], types: ["main_frame"]};
const base = url => url.split("#", 1)[0];
const validEntry = value =>
  typeof value === "string" && value.length > 0 && value.length <= MAX_ENTRY_LENGTH ? value : null;
const origin = url => {
  try {
    return new URL(url).origin;
  } catch {
    return null;
  }
};

function tabState(id) {
  let state = tabs.get(id);
  if (!state) {
    state = {
      current: null,
      committed: null,
      denied: new Set(),
      nonGet: false,
      verifiedEntries: new Set(),
      localEntries: new Set(),
    };
    tabs.set(id, state);
  }
  return state;
}

function remember(set, id) {
  set.delete(id);
  set.add(id);
  if (set.size > MAX_ENTRIES) set.delete(set.values().next().value);
}

function denyDocument(state, doc, entryId) {
  doc.local = true;
  if (entryId && !state.verifiedEntries.has(entryId)) {
    remember(state.localEntries, entryId);
  }
  if (doc.claimed) return;
  doc.claimed = true;
  const entry = state.current;
  if (entry && !entry.documentId && entry.target === doc.target) {
    entry.documentId = doc.documentId;
  } else if (doc.reload && !doc.hadNonGet) {
    doc.claimPending = true;
  }
}

browser.webNavigation.onCommitted.addListener(details => {
  const {tabId, frameId, documentId, url, transitionType, transitionQualifiers} = details;
  if (frameId !== 0 || tabId < 0) return;
  const existing = tabs.get(tabId);
  const hadNonGet = existing?.nonGet ?? false;
  if (existing) {
    existing.committed = null;
    existing.nonGet = false;
  }
  if (!documentId || !/^https?:/.test(url)) return;
  const state = existing ?? tabState(tabId);
  const redirectedForm = transitionType === "form_submit" &&
    !!transitionQualifiers?.includes("server_redirect");
  const reload = transitionType === "reload";
  const history = !!transitionQualifiers?.includes("forward_back");
  const doc = {
    documentId,
    target: base(url),
    local: redirectedForm,
    reload,
    history,
    hadNonGet,
    verified: false,
    claimed: false,
    claimPending: false,
  };
  state.committed = doc;
  if (redirectedForm) denyDocument(state, doc, null);
});

const isTopRequest = request => request.tabId >= 0 && request.frameId === 0 &&
  !request.incognito && typeof request.requestId === "string";

// Request IDs survive redirects. Keep non-GET evidence even if a different
// navigation starts (or fails) before the redirected GET reaches this tab.
browser.webRequest.onBeforeRequest.addListener(request => {
  if (!isTopRequest(request)) return;
  const {tabId, requestId, url, method} = request;
  const state = tabState(tabId);
  const doc = state.committed;
  const claimLateReload = !!doc?.claimPending;
  if (doc) doc.claimPending = false;
  state.current = null;
  if (state.denied === null) return;
  if (method !== "GET") {
    state.nonGet = true;
    state.denied.add(requestId);
    // If a terminal event is lost repeatedly, fail closed for this tab.
    if (state.denied.size > MAX_DENIED) state.denied = null;
    return;
  }
  if (state.denied.has(requestId)) return;
  state.nonGet = false;
  const target = base(url);
  const entry = {id: requestId, target, safe: false};
  if (claimLateReload && target === doc.target) entry.documentId = doc.documentId;
  state.current = entry;
}, filter);

browser.webRequest.onResponseStarted.addListener(request => {
  if (!isTopRequest(request)) return;
  const entry = tabs.get(request.tabId)?.current;
  if (entry?.id === request.requestId && request.method === "GET" &&
      entry.target === base(request.url)) entry.safe = true;
}, filter);

function finish(request) {
  if (!isTopRequest(request)) return;
  tabs.get(request.tabId)?.denied?.delete(request.requestId);
}
browser.webRequest.onCompleted.addListener(finish, filter);
browser.webRequest.onErrorOccurred.addListener(request => {
  finish(request);
  const state = tabs.get(request.tabId);
  const entry = state?.current;
  if (entry?.id === request.requestId) {
    state.current = null;
    if (state.committed && entry.documentId === state.committed.documentId) {
      state.committed.verified = false;
    }
  }
}, filter);

browser.tabs.onRemoved.addListener(id => {
  tabs.delete(id);
});

function rememberRewrite(tabId, documentId, url, entryId) {
  const state = tabs.get(tabId);
  const doc = state?.committed;
  if (!doc || doc.documentId !== documentId || !doc.verified || doc.local) return;
  if (!/^https?:/.test(url)) return;
  const currentOrigin = origin(url);
  if (!currentOrigin || currentOrigin !== origin(doc.target)) return;
  if (state.localEntries.has(entryId)) return;
  remember(state.verifiedEntries, entryId);
}

// document_start can run before the last redirect and response callbacks.
// Wait only for a matching request, and let just one document claim its result.
async function verified(tab, documentId, url, entryId, iconOnly = false) {
  let id;
  let observed = false;
  const target = base(url);
  for (const delay of [0, 20, 80, 200]) {
    if (delay) await new Promise(resolve => setTimeout(resolve, delay));
    const state = tabs.get(tab);
    const doc = state?.committed;
    if (doc?.documentId !== documentId) {
      if (observed) return false;
      continue;
    }
    observed = true;
    if (doc.target !== target) return false;
    // The icon script can run while the document is waiting for its GET.
    // It may read that answer but never claim a request or reject a visit.
    if (iconOnly) {
      if (doc.local) return false;
      if (!doc.verified) continue;
      return state.current?.documentId === documentId;
    }
    if (doc.local) {
      denyDocument(state, doc, entryId);
      return false;
    }
    if (!doc.verified) {
      // A refresh or Back visit can reissue a GET at a form result's address.
      // Require an already verified NavigationHistoryEntry ID for that visit.
      const needsHistoryProof = doc.reload || doc.history;
      const localEntry = entryId && state.localEntries.has(entryId);
      const verifiedEntry = entryId && state.verifiedEntries.has(entryId);
      if (localEntry || (needsHistoryProof && !verifiedEntry)) {
        denyDocument(state, doc, entryId);
        return false;
      }
    }
    const entry = state.current;
    if (id && entry?.id !== id) return false;
    if (!entry) continue;
    if (entry.documentId && entry.documentId !== documentId) {
      if (id) return false;
      continue;
    }
    if (entry.target !== doc.target) {
      if (id) return false;
      continue;
    }
    id = entry.id;
    if (!entry.safe) continue;
    entry.documentId ??= documentId;
    if (entry.documentId !== documentId) return false;
    doc.verified = true;
    if (entryId && !state.localEntries.has(entryId)) {
      remember(state.verifiedEntries, entryId);
    }
    return true;
  }
  if (!iconOnly && observed && entryId) {
    const state = tabs.get(tab);
    if (state?.committed?.documentId === documentId &&
        !state.committed.verified && !state.verifiedEntries.has(entryId)) {
      remember(state.localEntries, entryId);
    }
  }
  return false;
}

browser.runtime.onMessage.addListener((message, sender) => {
  if (sender.id !== browser.runtime.id || !sender.tab || sender.tab.incognito ||
      sender.frameId !== 0 || typeof sender.url !== "string" || !sender.documentId) return;
  if (message === "icon") return verified(sender.tab.id, sender.documentId, sender.url, null, true);
  if (!message || typeof message !== "object") return;
  const entry = validEntry(message.entry);
  if (message.type === "method") return verified(sender.tab.id, sender.documentId, sender.url, entry);
  if (message.type === "entry" && entry) {
    rememberRewrite(sender.tab.id, sender.documentId, sender.url, entry);
  }
});

// A frame may only tell its own top document that it was edited. The browser
// drops the message if that document has left the tab.
browser.runtime.onMessage.addListener((message, sender) => {
  if (sender.id !== browser.runtime.id || !sender.tab || sender.tab.incognito ||
      !(sender.frameId > 0) || message?.type !== "frame-edited" ||
      typeof message.top !== "string" || !message.top) return;
  browser.tabs.sendMessage(sender.tab.id, "frame-edited", {documentId: message.top}).catch(() => {});
});

// A linked comparison can ask about a control inside a frame. Ordinary tabs
// never load the script for that. Only the one document that the page around
// it named gets the question.
const compared = new Map();
async function askFrame(tabId, {probe, frameId, documentId}) {
  const place = {frameId, matchAboutBlank: true, runAt: "document_start"};
  const code = `(() => {
    if (typeof mellowTarget !== "function") return 0;
    if (browser.runtime.getDocumentId(window) !== ${JSON.stringify(documentId)}) return null;
    const memory = (globalThis.mellowMemory ??= {frames: true});
    const reply = mellowTarget(document, ${JSON.stringify(probe)}, undefined, memory);
    const inner = reply?.frame && memory.frame;
    return {reply, frame: inner ? {
      frameId: browser.runtime.getFrameId(inner),
      documentId: browser.runtime.getDocumentId(inner),
    } : null};
  })()`;
  const ask = async () => (await browser.tabs.executeScript(tabId, {...place, code}))[0];
  const seen = compared.get(tabId) ?? new Set();
  compared.set(tabId, seen.add(frameId));
  let answer = await ask();
  if (answer === 0) {
    await browser.tabs.executeScript(tabId, {...place, file: "target.js"});
    answer = await ask();
  }
  return answer || null;
}

browser.runtime.onMessage.addListener((message, sender) => {
  if (sender.id !== browser.runtime.id || !sender.tab || sender.tab.incognito ||
      sender.frameId !== 0 || message?.type !== "compare-frame" ||
      !Number.isInteger(message.probe?.id) || !(message.frameId > 0) ||
      typeof message.documentId !== "string") return;
  return askFrame(sender.tab.id, message).catch(() => null);
});

// Tell the page around a frame before the frame shows something else.
for (const event of ["onBeforeNavigate", "onCommitted"])
  browser.webNavigation[event].addListener(({tabId, frameId}) => {
    if (frameId > 0 && compared.get(tabId)?.has(frameId))
      browser.tabs.sendMessage(tabId, {type: "compare-moved", frameId}, {frameId: 0}).catch(() => {});
  });
browser.tabs.onRemoved.addListener(id => {
  compared.delete(id);
});
