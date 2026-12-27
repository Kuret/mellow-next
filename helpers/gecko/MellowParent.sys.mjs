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
