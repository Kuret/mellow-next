// MV2 registrations are global, even when requested for one tab. Serialize
// responses for the same address until the previous document has started.
// Include disabled sites in that queue so another tab cannot style them.
export class Documents {
  active = new Map();
  waiting = new Map();
  async register(d, doc) {
    const url = d.url.split("#", 1)[0];
    const previous = this.waiting.get(url);
    let release;
    const done = new Promise((resolve) => (release = resolve));
    this.waiting.set(url, done);
    const scripts = [];
    let timer;
    const cleanup = async () => {
      clearTimeout(timer);
      this.active.delete(d.requestId);
      await Promise.all(scripts.map((s) => s.unregister()));
      if (this.waiting.get(url) === done) this.waiting.delete(url);
      release();
    };
    if (previous) await previous;
    if (!doc || !(doc.css || doc.isolated || doc.main || doc.generic)) {
      await cleanup();
      return;
    }
    const match = new URL(url);
    const options = {
      matches: [match.protocol + "//" + match.hostname + "/*"],
      includeGlobs: [url.replace(/[?*\\]/g, "\\$&")],
      allFrames: d.type === "sub_frame",
      runAt: "document_start",
    };
    const register = async (extra) => {
      scripts.push(
        await browser.contentScripts.register({ ...options, ...extra }),
      );
    };
    const signature = JSON.stringify(d.requestId);
    try {
      if (doc.main) await register({ world: "MAIN", js: [{ code: doc.main }] });
      const js = [];
      if (doc.isolated) js.push({ code: doc.isolated });
      if (doc.generic) js.push({ file: "names.js" });
      js.push({
        code:
          "browser.runtime.sendMessage({started:" +
          signature +
          "}).catch(()=>{});",
      });
      await register({
        world: "ISOLATED",
        js,
        cssOrigin: "user",
        css: doc.css ? [{ code: doc.css }] : [],
      });
      this.active.set(d.requestId, {
        tabId: d.tabId,
        frameId: d.frameId,
        cleanup,
      });
      timer = setTimeout(() => this.finish(d), 10000);
    } catch (error) {
      await cleanup();
      throw error;
    }
  }
  finish({ requestId, tabId, frameId }) {
    const current = this.active.get(requestId);
    if (current?.tabId === tabId && current.frameId === frameId)
      return current.cleanup();
  }
}
