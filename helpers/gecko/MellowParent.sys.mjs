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
