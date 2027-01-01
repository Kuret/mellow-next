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
const documents = new Documents();
const file = async (name) =>
  new Uint8Array(
    await (await fetch(browser.runtime.getURL(name))).arrayBuffer(),
  );
const read = async (base) => new Uint8Array(await api.read(base));
const started = performance.now();
const loading = Promise.all([
  file("blocker.wasm"),
  mobile ? file("library.json") : read("library"),
])
  .then(([wasm, library]) => engine(wasm, library))
  .then((core) => ({ core, wasm: performance.now() - started }))
  .catch(() => null);
let port;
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

async function identity(tabId) {
  if (!mobile) return tabs.get(tabId)?.context || "";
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
      const key = await identity(d.tabId);
      if (key !== null) return await fn(d, key);
    } catch {}
    return { cancel: true };
  };
}
browser.webRequest.onBeforeRequest.addListener(
  guard((d, key) => filter.before(d, key)),
  all,
  ["blocking"],
);
browser.webRequest.onHeadersReceived.addListener(
  guard((d, key) => filter.headers(d, key)),
  frames,
  ["blocking", "responseHeaders"],
);
browser.webNavigation.onCommitted.addListener((d) => filter.committed(d));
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
  bindings.delete(tabs.get(id)?.session);
  tabs.delete(id);
  filter.close(id);
});

browser.runtime.onMessage.addListener((message, sender) => {
  if (sender.id !== browser.runtime.id || !sender.tab) return;
  const tabId = sender.tab.id,
    frameId = sender.frameId;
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
function enqueue(fn) {
  serial = serial.then(fn).catch(() => false);
  return serial;
}
async function install(update, context, reader, valid = () => true) {
  const { core, wasm } = await loading;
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
      if (command.type === "openStopped")
        return filter.openStopped(command.tabId, command.url);
      return false;
    }),
  );
} else {
  const cache = diskCache();
  function connect() {
    const current = (port = browser.runtime.connectNative("mellow_blocker"));
    const stream = transfer(cache, send);
    const wanted = new Map();
    current.onMessage.addListener((m) => {
      const { type, base, context, session, generation, tabId } = m;
      if (type === "chunk") stream.chunk(m);
      else if (
        type === "tab" &&
        /^[a-f0-9]{32}$/.test(session) &&
        typeof context === "string"
      ) {
        bindings.set(session, context);
        send({ type: "tabReady", session, context });
      } else if (type === "closed") {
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
