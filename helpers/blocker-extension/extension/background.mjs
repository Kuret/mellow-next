import { Exception } from "./once.mjs";
import { engine } from "./engine.mjs";
import { Filter } from "./filter.mjs";
import { Documents } from "./documents.mjs";
import { diskCache, transfer } from "./transfer.mjs";

const mobile = browser.runtime
  .getManifest()
  .permissions.includes("geckoViewAddons");
const api = browser.mellow;
const tabs = new Map(),
  bindings = new Map();
let keyed = false;
const documents = new Documents();
const once = new Exception(send);
const file = async (name) =>
  new Uint8Array(
    await (await fetch(browser.runtime.getURL(name))).arrayBuffer(),
  );
const read = async (base) => {
  const data = await api.read(base);
  if (data.failure) throw Error(data.failure);
  return new Uint8Array(data);
};
const started = performance.now();
const loading = Promise.all([
  file("blocker.wasm"),
  mobile ? file("library.json") : read("library"),
])
  .then(([wasm, library]) => engine(wasm, library))
  .then((core) => ({ core, wasm: performance.now() - started }))
  .catch((error) => ({ error }));
let port,
  measure = false;
function send(message) {
  port?.postMessage(message);
}
function report(tabId, event, context, documentId) {
  if (tabId < 0) return;
  if (!mobile) return api.report(tabId, { event, documentId });
  const session = tabs.get(tabId)?.session;
  if (session) send({ type: "event", session, context, tabId, event });
}
const filter = new Filter(report, (d, doc) => documents.register(d, doc));

async function identity({ tabId, type }) {
  // In a shared profile undefined means a worker. Null refuses the request,
  // including for an unbound view or a frame without one.
  if (!mobile) {
    const worker = tabId < 0 && !frames.types.includes(type);
    return tabs.get(tabId)?.context ?? (!keyed ? "" : worker ? undefined : null);
  }
  if (tabId < 0)
    return filter.current.size === 1
      ? filter.current.keys().next().value
      : null;
  if (!tabs.has(tabId)) tabs.set(tabId, await api.context(tabId));
  const { session, context } = tabs.get(tabId);
  return bindings.get(session) ?? context;
}

const all = { urls: ["http://*/*", "https://*/*", "ws://*/*", "wss://*/*"] };
const frames = {
  urls: all.urls.slice(0, 2),
  types: ["main_frame", "sub_frame"],
};
function guard(fn) {
  return async (d) => {
    try {
      const key = await identity(d);
      if (key !== null) return await fn(d, key);
    } catch {}
    return { cancel: true };
  };
}
browser.webRequest.onBeforeRequest.addListener(
  guard(async (d, key) => {
    const decision = once.request(d);
    if (decision !== undefined) return decision ? {} : { cancel: true };
    const result =
      key === undefined
        ? filter.detached(
            d,
            Array.from(tabs, ([id, tab]) => [id, tab.context]),
          )
        : await filter.before(d, key);
    if (
      result.redirectUrl?.startsWith("data:") &&
      (d.type === "xmlhttprequest" || d.type === "script")
    ) {
      return (await api.replace(d.requestId, result.redirectUrl))
        ? {}
        : { cancel: true };
    }
    return result;
  }),
  all,
  ["blocking"],
);
browser.webRequest.onHeadersReceived.addListener(
  guard(async (d, key) => {
    const page = once.pages.get(d.tabId);
    if (!page) {
      if (!measure) return filter.headers(d, key);
      const start = performance.now();
      const result = await filter.headers(d, key);
      api.report(d.tabId, { heldMs: performance.now() - start });
      return result;
    }
    if (
      page.ended ||
      !page.requestId ||
      (d.type === "main_frame" && d.requestId !== page.requestId)
    )
      return { cancel: true };
    await documents.register(d, null);
    return {};
  }),
  frames,
  ["blocking", "responseHeaders"],
);
browser.webNavigation.onCommitted.addListener((d) => {
  once.commit(d);
  filter.committed(d);
});
browser.webNavigation.onCreatedNavigationTarget?.addListener((d) =>
  once.end(d.sourceTabId),
);
for (const event of [
  browser.webRequest.onCompleted,
  browser.webRequest.onErrorOccurred,
]) {
  event.addListener((d) => {
    filter.finish(d);
    if (d.error) documents.finish(d);
  }, frames);
}
browser.tabs.onRemoved.addListener((id) => {
  once.closed(tabs.get(id)?.session);
  bindings.delete(tabs.get(id)?.session);
  tabs.delete(id);
  filter.close(id);
});

async function inherited(tabId, frameId) {
  const tab = filter.tabs.get(tabId);
  if (!tab?.policy || !tab.policy.active(tab.top)) return;
  const counts = tab.counts;
  const frames = await browser.webNavigation.getAllFrames({ tabId });
  if (filter.tabs.get(tabId)?.counts !== counts) return;
  let frame = frames.find((f) => f.frameId === frameId);
  if (!frame || !/^about:(blank|srcdoc)([?#]|$)/.test(frame.url)) return;
  while (frame && /^about:(blank|srcdoc)([?#]|$)/.test(frame.url))
    frame = frames.find((f) => f.frameId === frame.parentFrameId);
  if (!frame || !/^https?:/.test(frame.url)) return;
  const { css } = tab.policy.document(frame.url, tab.top);
  if (css)
    await browser.tabs.insertCSS(tabId, {
      frameId,
      matchAboutBlank: true,
      cssOrigin: "user",
      code: css,
    });
}

browser.runtime.onMessage.addListener((message, sender) => {
  if (sender.id !== browser.runtime.id || !sender.tab) return;
  const tabId = sender.tab.id,
    frameId = sender.frameId;
  if (
    message.inherited &&
    frameId &&
    /^about:(blank|srcdoc)([?#]|$)/.test(sender.url)
  )
    return inherited(tabId, frameId).catch(() => {});
  if (message.started)
    return documents.finish({ requestId: message.started, tabId, frameId });
  const names = (value) =>
    Array.isArray(value) &&
    value.length <= 128 &&
    value.every((n) => typeof n === "string" && n.length <= 128);
  if (!names(message.classes) || !names(message.ids)) return;
  const selectors = filter.selectors(sender, message.classes, message.ids);
  if (!selectors.length) return;
  return browser.tabs
    .insertCSS(tabId, {
      frameId,
      cssOrigin: "user",
      runAt: "document_start",
      code: selectors.map((s) => s + "{display:none!important}").join("\n"),
    })
    .catch(() => {});
});

let serial = Promise.resolve();
function enqueue(fn, explain = false) {
  serial = serial
    .then(fn)
    .catch((error) =>
      explain ? { failure: String(error?.message || error) } : false,
    );
  return serial;
}
async function install(update, context, reader, valid = () => true) {
  const { core, wasm, error } = await loading;
  if (error) throw error;
  const before = performance.now();
  const policy = await core.policy(update, reader);
  if (!valid()) {
    policy.free();
    return false;
  }
  filter.install(policy, update.generation, context);
  return { wasm, policy: performance.now() - before, bytes: core.bytes };
}

if (!mobile) {
  let latest;
  api.onCommand.addListener((command) =>
    enqueue(async () => {
      if (command.type === "rules") {
        measure = command.measure === true;
        if (command.space !== undefined) {
          keyed = true;
          return install(command, command.space, read);
        }
        const result = await install(command, "", read);
        latest = command;
        for (const context of ["on", "off"])
          if (filter.current.has(context))
            await install(
              {
                ...command,
                overlay: { ...command.overlay, enabled: context === "on" },
              },
              context,
              read,
            );
        return result;
      }
      if (command.type === "bind") {
        if (tabs.has(command.tabId) || !filter.current.has(command.space))
          return false;
        tabs.set(command.tabId, { context: command.space });
        return true;
      }
      if (command.type === "forget") {
        filter.forget(command.space);
        return true;
      }
      if (command.type === "switch") {
        const context = command.enabled ? "on" : "off";
        if (!filter.current.has(context))
          await install(
            {
              ...latest,
              overlay: { ...latest.overlay, enabled: command.enabled },
            },
            context,
            read,
          );
        tabs.set(command.tabId, { context });
        return true;
      }
      if (command.type === "popup") {
        const { tabId, url, source } = command;
        if (!filter.tabs.get(tabId)?.policy) return false;
        const verdict = await filter.before({
          tabId,
          url,
          documentUrl: source,
          type: "popup",
          method: "GET",
        });
        return !verdict.cancel && !verdict.redirectUrl;
      }
      if (command.type === "openStopped")
        return filter.openStopped(command.tabId, command.url);
      return false;
    }, command.type === "rules"),
  );
} else {
  const cache = diskCache();
  function connect() {
    const current = (port = browser.runtime.connectNative("mellow_blocker"));
    const stream = transfer(cache, send);
    const wanted = new Map();
    async function allow(session, url) {
      // Only a chrome-owned session id can select a target. The app can
      // request this just after open(), before the new tab becomes visible.
      for (let attempt = 0; attempt < 30 && port === current; ++attempt) {
        const open = await browser.tabs.query({});
        const sessions = await Promise.all(
          open.map((t) => api.context(t.id).catch(() => null)),
        );
        const entry = sessions.find((t) => t?.session === session);
        if (!entry) {
          await new Promise((resolve) => setTimeout(resolve, 50));
          continue;
        }
        if (
          port !== current ||
          bindings.has(session) ||
          wanted.has(entry.context) ||
          filter.current.has(entry.context) ||
          filter.tabs.has(entry.tabId) ||
          sessions.some(
            (other) =>
              other && other !== entry && other.context === entry.context,
          )
        )
          return false;
        if (!once.allow(entry, session, url)) return false;
        tabs.set(entry.tabId, entry);
        return true;
      }
      return false;
    }
    current.onMessage.addListener((m) => {
      const { type, base, context, session, generation, tabId } = m;
      if (type === "chunk") stream.chunk(m);
      else if (type === "openUnfiltered" && /^[a-f0-9]{32}$/.test(session)) {
        allow(session, m.url)
          .catch(() => false)
          .then((ok) => {
            if (port === current)
              send({
                type: ok ? "allowed" : "error",
                session,
                unfiltered: true,
              });
          });
      } else if (
        type === "tab" &&
        /^[a-f0-9]{32}$/.test(session) &&
        typeof context === "string"
      ) {
        bindings.set(session, context);
        send({ type: "tabReady", session, context });
      } else if (type === "closed") {
        once.closed(session);
        bindings.delete(session);
        for (const [id, t] of tabs)
          if (t.session === session) {
            tabs.delete(id);
            filter.close(id);
          }
      } else if (type === "forget") {
        wanted.delete(context);
        filter.forget(context);
      } else if (type === "openStopped") {
        if (
          tabs.has(tabId) &&
          (bindings.get(tabs.get(tabId).session) ?? tabs.get(tabId).context) ===
            context &&
          filter.openStopped(tabId, m.url)
        )
          send({
            type: "allowed",
            context,
            tabId,
            session: tabs.get(tabId).session,
          });
      } else if (
        type === "rules" &&
        typeof context === "string" &&
        Number.isSafeInteger(generation)
      ) {
        wanted.set(context, m);
        const valid = () => port === current && wanted.get(context) === m;
        enqueue(async () => {
          if (!valid()) return;
          try {
            if (await install(m, context, (key) => stream.read(key), valid))
              send({ type: "ready", context, generation });
          } catch {
            if (valid()) send({ type: "error", context, generation });
          }
        });
      }
    });
    current.onDisconnect.addListener(() => {
      stream.abort();
      port = null;
      setTimeout(connect, 500);
    });
    send({ type: "hello", version: 1 });
  }
  connect();
}
