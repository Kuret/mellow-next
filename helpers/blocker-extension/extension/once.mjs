// The app creates an empty private session for a single confirmed address.
// Never turn off the shared policy, even temporarily. An expired session
// remains closed to network requests until Gecko destroys its tab.
export class Exception {
  pages = new Map();
  used = new Set();
  constructor(send) {
    this.send = send;
  }
  allow(tab, session, url) {
    if (
      !tab?.private ||
      !tab.blank ||
      !tab.context ||
      tab.session !== session ||
      this.pages.has(tab.tabId) ||
      this.used.has(tab.context)
    )
      return false;
    const target = new URL(url);
    if (
      !["https:", "http:"].includes(target.protocol) ||
      target.username ||
      target.password
    )
      return false;
    target.hash = "";
    this.used.add(tab.context);
    this.pages.set(tab.tabId, { session, url: target.href });
    return true;
  }
  request(d) {
    const page = this.pages.get(d.tabId);
    if (!page) return undefined;
    if (page.ended) return false;
    if (d.type !== "main_frame") return !!page.requestId;
    if (!page.requestId && d.method === "GET" && d.url === page.url) {
      page.requestId = d.requestId;
      return true;
    }
    this.end(d.tabId);
    return false;
  }
  commit({ tabId, frameId, documentId, url }) {
    const page = this.pages.get(tabId);
    if (!page || frameId !== 0 || page.ended || !page.requestId) return;
    if (page.documentId || url.split("#", 1)[0] !== page.url)
      return this.end(tabId);
    page.documentId = documentId;
  }
  end(tabId) {
    const page = this.pages.get(tabId);
    if (!page || page.ended) return;
    page.ended = true;
    this.send({ type: "ended", session: page.session, unfiltered: true });
  }
  closed(session) {
    for (const [id, page] of this.pages)
      if (page.session === session) this.pages.delete(id);
  }
}
