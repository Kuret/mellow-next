// The per-window receiver validates both the sender and each event. No
// message from content may invoke arbitrary browser commands.
const receivers = new WeakMap();

export function listenToPage(host, listener) {
  receivers.set(host, listener);
}

export class MellowParent extends JSWindowActorParent {
  receiveMessage({ name, data }) {
    if (!this.manager.isCurrentGlobal) return;
    const host = this.browsingContext.top.embedderElement;
    receivers.get(host)?.(host, name, data);
  }
}
// Only the top-level, registered popup has a receiver. The browser chrome
// checks the source tab, principal and exact pinned extension resource.
const popups = new WeakMap();
export function listenToPopup(host, listener) {
  popups.set(host, listener);
}

export class MellowAddonParent extends JSWindowActorParent {
  receiveMessage({ name, data }) {
    if (name !== "OpenPanel" || !this.manager.isCurrentGlobal) return;
    if (this.browsingContext.parent) return;
    popups.get(this.browsingContext.embedderElement)?.(data);
  }
}
