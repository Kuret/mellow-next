const kinds = {
  popup: "Popup",
  main_frame: "Document",
  sub_frame: "Frame",
  script: "Script",
  stylesheet: "Style",
  image: "Image",
  imageset: "Image",
  font: "Font",
  media: "Media",
  xmlhttprequest: "Fetch",
  object: "Object",
  object_subrequest: "Object",
  ping: "Ping",
  beacon: "Ping",
  websocket: "WebSocket",
};
const cancel = { cancel: true };
const cap = (n) => Math.min(n + 1, 0xffffffff);
const address = (url) => url.split("#", 1)[0];

function hostOf(url) {
  const host = new URL(url).hostname;
  if (
    host.length <= 253 &&
    (host.startsWith("[") ||
      host
        .split(".")
        .every((label) => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(label)))
  )
    return host;
}

// At most 100 host/kind pairs per document. Deliver changed totals in batches
// of twenty so replacing a row never doubles a count.
class Counts {
  constructor(enabled) {
    this.enabled = enabled;
    this.blocked = 0;
    this.rows = new Map();
    this.changed = new Set();
  }
  hit(url, kind) {
    this.blocked = cap(this.blocked);
    const host = hostOf(url);
    if (!host) return;
    const key = kind + ":" + host;
    const count = cap(this.rows.get(key)?.count || 0);
    this.rows.delete(key);
    this.rows.set(key, { host, kind, count });
    this.changed.delete(key);
    this.changed.add(key);
    if (this.rows.size > 100) {
      const oldest = this.rows.keys().next().value;
      this.rows.delete(oldest);
      this.changed.delete(oldest);
    }
  }
  batch() {
    const keys = Array.from(this.changed).reverse().slice(0, 20);
    const recent = keys.map((key) => {
      this.changed.delete(key);
      return this.rows.get(key);
    });
    return {
      Filtering: { enabled: this.enabled, blocked: this.blocked, recent },
    };
  }
}

// A Filter belongs to a Space. A main request keeps its snapshot across
// redirects. The previous document still owns requests until response headers.
export class Filter {
  constructor(send, register) {
    this.send = send;
    this.register = register;
    this.ready = new Promise((resolve) => (this.wake = resolve));
    this.tabs = new Map();
    this.pending = new Map();
    this.policies = new Set();
    this.current = new Map();
  }
  install(policy, generation, context = "") {
    policy.context = context;
    this.policies.add(policy);
    this.current.set(context, policy);
    this.generation = generation;
    this.wake();
    this.collect();
  }
  fail() {
    this.wake();
    this.current.clear();
    this.pending.clear();
    for (const id of this.tabs.keys()) this.close(id);
    this.collect();
  }
  collect() {
    const live = new Set(this.current.values());
    for (const nav of this.pending.values()) live.add(nav.policy);
    for (const tab of this.tabs.values()) live.add(tab.policy);
    for (const p of this.policies)
      if (!live.has(p)) {
        p.free();
        this.policies.delete(p);
      }
  }
  forget(context) {
    this.current.delete(context);
    for (const [id, tab] of this.tabs)
      if (tab.policy?.context === context) this.close(id);
    for (const [id, nav] of this.pending)
      if (nav.policy.context === context) this.pending.delete(id);
    this.collect();
  }
  close(id) {
    clearTimeout(this.tabs.get(id)?.timer);
    this.tabs.delete(id);
    for (const [key, nav] of this.pending)
      if (nav.id === id) this.pending.delete(key);
    this.collect();
  }
  finish({ requestId }) {
    if (this.pending.delete(requestId)) this.collect();
  }
  tab(id) {
    if (!this.tabs.has(id))
      this.tabs.set(id, { id, frames: new Map(), last: -Infinity });
    return this.tabs.get(id);
  }
  report(tab) {
    if (tab.timer || !tab.documentId) return;
    const flush = () => {
      tab.timer = null;
      tab.last = performance.now();
      this.send(tab.id, tab.counts.batch(), tab.policy.context, tab.documentId);
      if (tab.counts.changed.size) this.report(tab);
    };
    const delay = 250 - (performance.now() - tab.last);
    if (delay <= 0) flush();
    else tab.timer = setTimeout(flush, Math.ceil(delay));
  }
  openStopped(id, url) {
    const tab = this.tabs.get(id);
    if (!tab || tab.stopped !== url) return false;
    tab.once = url;
    tab.stopped = null;
    return true;
  }
  async before(d, context = "") {
    if (!this.current.size) await this.ready;
    if (!this.current.size) return cancel;
    const kind = kinds[d.type] || "Other";
    const main = kind === "Document";
    const tab = this.tab(d.tabId);
    const source = d.documentUrl || d.originUrl || "";
    const top = main ? d.url : tab.top || source;
    let policy = tab.policy || this.current.get(context);
    if (main) {
      policy =
        this.pending.get(d.requestId)?.policy || this.current.get(context);
      if (!policy) return cancel;
      this.pending.set(d.requestId, { id: d.tabId, policy });
    }
    if (!policy) return cancel;
    const result = policy.check({
      url: d.url,
      kind,
      top,
      source,
      method: d.method,
    });
    if (main) {
      const once = tab.once === d.url;
      tab.once = tab.stopped = null;
      if (result === "Stop" && !once) {
        this.finish(d);
        tab.stopped = d.url;
        this.send(d.tabId, { Stopped: { url: d.url } }, policy.context);
        return cancel;
      }
    }
    if (result === "Allow" || result === "Stop") return {};
    if (!main && tab.counts) {
      tab.counts.hit(d.url, kind);
      this.report(tab);
    }
    return result === "Block" ? cancel : result;
  }
  // A service or shared worker belongs to the profile and its requests name no
  // tab. Apply the policies of all Spaces with an open view, the strictest
  // answer first. Each view keeps the snapshot of its current document.
  detached(d, views) {
    const policies = new Set();
    for (const [id, context] of views) {
      const policy = this.tabs.get(id)?.policy ?? this.current.get(context);
      if (policy) policies.add(policy);
    }
    if (!policies.size) return cancel;
    const source = d.documentUrl || d.originUrl || "";
    let answer = {};
    for (const policy of policies) {
      const result = policy.check({
        url: d.url,
        kind: kinds[d.type] || "Other",
        top: source,
        source,
        method: d.method,
      });
      if (result === "Block") return cancel;
      if (result === "Allow" || result === "Stop") continue;
      if (!answer.redirectUrl?.startsWith("data:")) answer = result;
    }
    return answer;
  }
  committed({ tabId, frameId, documentId, url }) {
    const tab = this.tabs.get(tabId);
    if (frameId !== 0 || !tab?.top || address(tab.top) !== address(url)) return;
    tab.documentId = documentId;
    this.report(tab);
  }
  async headers(d, context = "") {
    if (!this.current.size) await this.ready;
    if (!this.current.size) return cancel;
    if (
      (d.statusCode >= 300 && d.statusCode < 400 && d.statusCode !== 304) ||
      [204, 205].includes(d.statusCode) ||
      d.responseHeaders?.some(
        (h) =>
          h.name.toLowerCase() === "content-disposition" &&
          /^attachment/i.test(h.value),
      )
    )
      return {};
    const tab = this.tab(d.tabId);
    if (d.type === "main_frame") {
      const nav = this.pending.get(d.requestId);
      if (!nav || nav.id !== d.tabId) return cancel;
      this.pending.delete(d.requestId);
      tab.frames.clear();
      tab.policy = nav.policy;
      tab.top = d.url;
      clearTimeout(tab.timer);
      tab.timer = null;
      tab.documentId = null;
      tab.counts = new Counts(tab.policy.active(d.url));
      this.report(tab);
      this.collect();
    }
    const policy = tab.policy || this.current.get(context);
    if (!policy) return cancel;
    const top = tab.top || d.documentUrl || d.url;
    tab.frames.delete(d.frameId);
    if (!policy.active(top)) {
      await this.register(d, null);
      return {};
    }
    const doc = policy.document(d.url, top);
    if (doc.generic) tab.frames.set(d.frameId, address(d.url));
    await this.register(d, doc);
    if (!doc.csp) return {};
    return {
      responseHeaders: [
        ...(d.responseHeaders || []),
        { name: "Content-Security-Policy", value: doc.csp },
      ],
    };
  }
  selectors(sender, classes, ids) {
    const tab = this.tabs.get(sender.tab.id);
    if (!tab?.policy || tab.frames.get(sender.frameId) !== address(sender.url))
      return [];
    return tab.policy.selectors(sender.url, tab.top, classes, ids);
  }
}
