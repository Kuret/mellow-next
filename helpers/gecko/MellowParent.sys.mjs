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
    receivers.get(host)?.(host, name, data, this.manager);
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
// Issued by the profile coordinator for a particular newly opened chrome
// window. Web content has no way to acquire or choose a window handle.
const windows = new WeakMap();
export function bindView(window, connection) {
  windows.set(window, connection);
}
export function takeView(window) {
  const view = windows.get(window);
  windows.delete(window);
  return view;
}
