// Route Firefox's own site prompts in this dedicated helper. Only the
// current top-level content principal can supply the security origin.
// No script is injected into pages and no prompt can open a system window.
function installPageDialogs(owners) {
  const { PromptParent } = ChromeUtils.importESModule(
    "resource:///actors/PromptParent.sys.mjs",
  );
  const receive = PromptParent.prototype.receiveMessage;
  PromptParent.prototype.receiveMessage = function (message) {
    if (message.name !== "Prompt:Open") return receive.call(this, message);
    const context = this.browsingContext;
    const owner = owners.get(context.top.embedderElement);
    const args = message.data;
    const cancel = { ok: false, buttonNumClicked: 1, value: null };
    if (!owner) {
      if (
        context.isContent &&
        args.modalType === Services.prompt.MODAL_TYPE_CONTENT
      )
        return cancel;
      return receive.call(this, message);
    }
    if (args.inPermitUnload) return { ok: true, buttonNumClicked: 0 };
    if (
      !owner.dialogs ||
      context.parent ||
      !this.windowContext.isActiveInTab ||
      !this.manager.isCurrentGlobal ||
      this.manager !== context.currentWindowGlobal ||
      args.modalType !== Services.prompt.MODAL_TYPE_CONTENT
    )
      return cancel;
    const principal = this.manager.documentPrincipal;
    if (
      !principal?.isContentPrincipal ||
      !principal.equals(args.promptPrincipal)
    )
      return cancel;
    const source = this.manager.documentURI?.spec;
    if (!web(source) || new URL(source).origin !== principal.originNoSuffix)
      return cancel;
    return (
      owner.dialogs.show(this.manager, principal.originNoSuffix, args) ?? cancel
    );
  };
}

function pageDialogs(view, setDialog) {
  let next = 0,
    budget = 0,
    hidden = false,
    active = null;
  const unsafe =
    /[\x00-\x1f\x7f-\x9f\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/u;
  function show(document, origin, args) {
    if (
      closed ||
      hidden ||
      active ||
      budget >= 3 ||
      next >= 0xffffffff ||
      view.active !== browser ||
      origin.length > 300 ||
      typeof args.text !== "string"
    )
      return;
    // Firefox uses the Check variants for rapid prompts. A cancellation
    // mutes this view until a new local gesture, without a profile grant.
    const kind = {
      alert: "Alert",
      alertCheck: "Alert",
      confirm: "Confirm",
      confirmCheck: "Confirm",
      prompt: "Prompt",
    }[args.promptType];
    if (typeof kind !== "string") return;
    const message = args.text.replace(/\r\n?/g, "\n").replace(/\t/g, " ");
    const initial = kind === "Prompt" ? (args.value ?? "") : "";
    if (
      typeof initial !== "string" ||
      unsafe.test(initial) ||
      unsafe.test(message.replace(/\n/g, "")) ||
      message.split("\n", 13).length > 12 ||
      encode.encode(message).length > 4096 ||
      encode.encode(initial).length > 4096
    )
      return;
    const id = ++next;
    setDialog(true);
    budget++;
    return new Promise((resolve) => {
      active = {
        id,
        kind,
        document,
        resolve,
        timer: setTimeout(() => close(null), 90000),
      };
      emit({ Dialog: { Show: { id, kind, origin, message, initial } } });
    });
  }
  function close(value) {
    if (!active) return;
    const { id, document, resolve, timer } = active;
    active = null;
    setDialog(false);
    clearTimeout(timer);
    const ok =
      typeof value === "string" &&
      !hidden &&
      !closed &&
      view.active === browser &&
      browser.browsingContext?.currentWindowGlobal === document &&
      document.isCurrentGlobal;
    if (!ok) budget = 3;
    emit({ Dialog: { Closed: id } });
    resolve({ ok, checked: false, value: ok ? value : null });
  }
  window.addEventListener("unload", () => close(null), { once: true });
  return {
    show,
    answer({ id, value }) {
      if (
        active?.id !== id ||
        (value !== null &&
          (typeof value !== "string" ||
            unsafe.test(value) ||
            encode.encode(value).length > 4096 ||
            (active.kind !== "Prompt" && value !== "")))
      )
        return;
      close(value);
    },
    freeze(frozen) {
      hidden = frozen;
      if (frozen) close(null);
    },
    navigate() {
      close(null);
      budget = 0;
    },
    input() {
      if (!hidden && !active) budget = 0;
    },
  };
}
