export function keyboard(window, actor) {
  let composing = null;
  const tip = Cc["@mozilla.org/text-input-processor;1"].createInstance(
    Ci.nsITextInputProcessor,
  );
  const notify = {
    onNotify(processor, event) {
      if (
        event.type === "request-to-commit" ||
        event.type === "request-to-cancel"
      ) {
        composing = null;
        if (event.type === "request-to-commit") processor.commitComposition();
        else processor.cancelComposition();
      }
      return true;
    },
  };
  const names = new Map([
    [8, "Backspace"],
    [9, "Tab"],
    [13, "Enter"],
    [27, "Escape"],
    [32, " "],
    [33, "PageUp"],
    [34, "PageDown"],
    [35, "End"],
    [36, "Home"],
    [37, "ArrowLeft"],
    [38, "ArrowUp"],
    [39, "ArrowRight"],
    [40, "ArrowDown"],
    [45, "Insert"],
    [46, "Delete"],
  ]);
  // A headless window has no native widget key bindings. Use Gecko's
  // synthetic input transaction in the focused content process, as its
  // virtual keyboard does. This is intentionally a test adapter.
  const positions = {
    32: "Space",
    186: "Semicolon",
    187: "Equal",
    188: "Comma",
    189: "Minus",
    190: "Period",
    191: "Slash",
    192: "Backquote",
    219: "BracketLeft",
    220: "Backslash",
    221: "BracketRight",
    222: "Quote",
  };
  function code(vk) {
    if (vk >= 65 && vk <= 90) return "Key" + String.fromCharCode(vk);
    if (vk >= 48 && vk <= 57) return "Digit" + String.fromCharCode(vk);
    return positions[vk] || names.get(vk) || "";
  }
  const pressed = new Map();
  function key(data) {
    // Browser shortcuts belong to the GPUI window. Never activate privileged
    // chrome actions such as a file picker by replaying unknown shortcuts.
    if (data.modifiers & (4 | 8 | 128)) return;
    let name = names.get(data.code) || data.text;
    if (!data.down) name = pressed.get(data.code);
    if (!name || !tip.beginInputTransactionForTests(window, notify)) return;
    if (data.down) pressed.set(data.code, name);
    else pressed.delete(data.code);
    const flags =
      names.has(data.code) && data.code !== 32
        ? tip.KEY_NON_PRINTABLE_KEY
        : tip.KEY_FORCE_PRINTABLE_KEY;
    const event = new window.KeyboardEvent("", {
      key: name,
      code: code(data.code),
      keyCode: data.code,
      shiftKey: !!(data.modifiers & 2),
    });
    if (data.down) tip.keydown(event, flags);
    else tip.keyup(event, flags);
  }

  // A candidate window needs one local rectangle, never the field contents.
  function bounds() {
    try {
      const utils = window.windowUtils;
      const rect = utils.sendQueryContentEvent(
        utils.QUERY_CARET_RECT,
        0,
        0,
        0,
        0,
        utils.QUERY_CONTENT_FLAG_OFFSET_RELATIVE_TO_INSERTION_POINT,
      );
      if (rect.succeeded && rect.height > 0) {
        actor.sendAsyncMessage("CompositionBounds", {
          x: rect.left,
          y: rect.top,
          height: rect.height,
        });
      }
    } catch {
      // A detached editor may have lost its selection during composition.
    }
  }

  function cancel() {
    composing = null;
    if (tip.hasComposition) tip.cancelComposition();
  }

  function composition(action) {
    if (action === "CancelComposition") return cancel();
    const update = action.Compose;
    const element = window.document.activeElement;
    if (update?.initial) {
      cancel();
      if (!element || !tip.beginInputTransactionForTests(window, notify))
        return;
      composing = element;
    } else if (!composing || composing !== element || !tip.hasComposition) {
      cancel();
      return;
    }
    if (update) {
      const { text, start, end } = update;
      tip.setPendingCompositionString(text);
      if (start === end) {
        tip.appendClauseToPendingComposition(text.length, tip.ATTR_RAW_CLAUSE);
      } else {
        if (start)
          tip.appendClauseToPendingComposition(start, tip.ATTR_RAW_CLAUSE);
        tip.appendClauseToPendingComposition(
          end - start,
          tip.ATTR_SELECTED_CLAUSE,
        );
        if (end < text.length)
          tip.appendClauseToPendingComposition(
            text.length - end,
            tip.ATTR_RAW_CLAUSE,
          );
      }
      tip.setCaretInPendingComposition(end);
      // Gecko suppresses a repeated string, clause and caret as a
      // redundant update. That reports false even when the previous
      // preedit is still active. A failed initial event has no such owner.
      const dispatched = tip.flushPendingComposition();
      if (
        (dispatched || !update.initial) &&
        composing === element &&
        window.document.activeElement === element &&
        tip.hasComposition
      ) {
        bounds();
      } else {
        cancel();
      }
    } else {
      composing = null;
      if (action === "FinishComposition") tip.commitComposition();
      else if (action.CommitComposition)
        tip.commitCompositionWith(action.CommitComposition);
    }
  }

  return (action) => {
    if (action.Key) key(action.Key);
    else if (action.Text && tip.beginInputTransactionForTests(window, notify)) {
      tip.commitCompositionWith(action.Text);
    } else if (
      actor &&
      (action.Compose ||
        action.CommitComposition ||
        action === "FinishComposition" ||
        action === "CancelComposition")
    ) {
      composition(action);
    }
  };
}

// Wayland focus and the control socket are separate queues. A key typed
// immediately after switching panes can arrive before keyboard.enter.
// Wait briefly for this exact document and focused element. Never retarget
// pending input after a navigation, focus change, timeout or actor shutdown.
async function deliverKey(actor, data, field = null) {
  const doc = actor.document;
  if (!doc || !actor.manager.isCurrentGlobal) return false;
  if (data === "CancelComposition") {
    actor.pending = null;
    actor.keys?.(data);
    return true;
  }
  if (!doc.hasFocus()) {
    const element = doc.activeElement;
    const deadline = Date.now() + 200;
    const token = (actor.pending = {});
    do {
      await new Promise((resolve) =>
        actor.contentWindow.setTimeout(resolve, 8),
      );
      if (
        actor.pending !== token ||
        Date.now() > deadline ||
        !actor.manager.isCurrentGlobal ||
        actor.document !== doc ||
        doc.activeElement !== element
      )
        return false;
    } while (!doc.hasFocus());
    actor.pending = null;
  }
  // Recheck after the focus wait, including a blur and refocus of
  // the same element. Never deliver to another field on this document.
  if (field !== null && !actor.acceptsField(field)) {
    return data.Key?.down === false;
  }
  actor.keys ??= keyboard(actor.contentWindow, actor);
  actor.keys(data);
  return true;
}

// What a linked pane has seen of each document, out of reach of its scripts.
const memories = new WeakMap();

/**
 * Hear from the compositor how far it has scrolled. Right after a page opens it
 * can forget to tell the page, and only says it again after a new layer tree.
 * That costs a paint, so do it only for a page that seems to be at the top.
 */
function scrolled(win) {
  return new Promise((resolve) => {
    const topic = "apz-repaints-flushed";
    const done = () => {
      win?.clearTimeout(timer);
      Services.obs.removeObserver(done, topic);
      resolve();
    };
    Services.obs.addObserver(done, topic);
    const timer = win?.setTimeout(done, 120);
    const utils = win?.windowUtils;
    if (win && !win.scrollX && !win.scrollY) utils.updateLayerTree();
    if (!utils?.flushApzRepaints()) done();
  });
}

// A one-time code is a secret even when it was typed by hand. Follow the
// form scanner's names for pages that omit the autocomplete token.
function hinted(field) {
  const attr = (name) => (field.getAttribute(name) ?? "").slice(0, 256);
  if (/password|one-time-code|cc-/i.test(attr("autocomplete"))) return true;
  if (field.localName !== "input") return false;
  const words = ["id", "name", "aria-label", "placeholder"]
    .map(attr)
    .join(" ")
    .replace(/(\p{Ll})(\p{Lu})/gu, "$1 $2")
    .toLowerCase()
    .split(/[^\p{L}\p{N}]+/u);
  return (
    words.some((word) => /^(?:[th]?otp|2fa|mfa)(?:code|[0-9]+)?$/.test(word)) ||
    /twofactor|onetime(?:code|pass|pin)|authenticat(?:or|ion)code|verificationcode|verificatiecode|bestätigungscode|验证码|驗證碼/.test(
      words.join(""),
    )
  );
}

// Only answer for this exact document. A parent-process progress request
// often lacks nsIHttpChannel, especially on cross-site navigations.
export class MellowChild extends JSWindowActorChild {
  passwords = new WeakSet();

  // Only actor queries from browser chrome reach these methods. Retain the
  // recognition handles for this document, never a copy of the input.
  stopForms() {
    this.choice = null;
    const owner = this.formOwner;
    this.formOwner = null;
    if (!owner) return;
    owner.navigation?.removeEventListener("navigate", owner.cancel, true);
    this.scanner?.stop();
  }

  currentForm(owner) {
    const doc = this.document;
    return owner && owner === this.formOwner &&
      this.manager.isCurrentGlobal && this.manager.innerWindowId === owner.document.top &&
      !this.browsingContext.parent && !this.browsingContext.docShell.isNavigating &&
      doc === owner.doc && this.contentWindow.document === doc &&
      this.contentWindow.isSecureContext && doc.nodePrincipal.isContentPrincipal &&
      doc.nodePrincipal.originNoSuffix === owner.document.origin;
  }

  formMessage(name, data) {
    const bytes = data.bytes;
    try {
      if (name === "FormWatch") {
        this.stopForms();
        const owner = this.formOwner = {
          epoch: data.epoch, document: data.document, doc: this.document,
          navigation: this.contentWindow.navigation,
          // A sign-in can change the address without leaving the document.
          // Only a watch for submissions outlives that, never a chosen field.
          cancel: event => {
            if (!data.submits || event.destination?.sameDocument !== true)
              return this.stopForms();
            this.choice = this.writing = null;
          },
        };
        if (!this.currentForm(owner)) return false;
        this.scanner ??= createFormScanner(this.contentWindow, owner.doc);
        owner.navigation?.addEventListener("navigate", owner.cancel, true);
        if (data.forms) this.watchForms(owner);
        if (data.submits) this.watchSubmits(owner);
        return true;
      }
      const owner = this.formOwner;
      if (owner?.epoch !== data.epoch) return name === "FormFill" ? "Refused" : false;
      if (name === "FormStop") return this.stopForms();
      if (name === "FormRenew") {
        // The parent forgot its report with the old address. Describe this
        // same document again, along with the box of its focused field.
        this.choice = this.writing = null;
        if (owner.watching && this.currentForm(owner)) this.watchForms(owner);
        return;
      }
      if (name === "FormDrop") {
        if (this.choice?.ticket === data.ticket) this.choice = null;
        return;
      }
      if (name === "FormForget") return this.scanner.drop(data.id);
      if (name === "FormTake") return this.takeLogin(owner, data);
      if (name === "FormPrepare") {
        this.choice = null;
        if (!this.currentForm(owner) || !owner.doc.hasFocus() ||
            JSON.stringify(data.target.document) !== JSON.stringify(owner.document) ||
            !this.scanner.prepare(data.target)) return false;
        this.choice = {
          target: data.target, ticket: data.ticket, expires: ChromeUtils.now() + 60000,
        };
        return true;
      }
      if (name !== "FormFill") return false;
      const choice = this.choice;
      this.choice = null;
      const guard = () => this.writing === choice && this.currentForm(owner) &&
        ChromeUtils.now() < choice.expires && owner.doc.hasFocus();
      if (!choice || choice.ticket !== data.ticket || this.writing) return "Refused";
      this.writing = choice;
      try {
        if (!guard()) return "Refused";
        const values = Object.create(null);
        const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
        let start = 0;
        for (const [role, size] of data.lengths) {
          const value = decoder.decode(bytes.subarray(start, start + size));
          if (!value || value.includes("\0")) return "Refused";
          values[role] = value;
          start += size;
        }
        if (start !== bytes.length) return "Refused";
        bytes.fill(0);
        // Selection changes can fire inside a page's input handler. Neither
        // a username nor a code belongs on the ordinary clipboard route.
        this.privateFields = true;
        return this.scanner.fill(choice.target, values, guard);
      } finally {
        this.writing = null;
      }
    } catch {
      return name === "FormFill" ? "Refused" : false;
    } finally {
      bytes?.fill(0);
    }
  }

  // A box carries a revision, a field number and integers, never a value.
  watchForms(owner) {
    owner.watching = true;
    const send = (name, data) => {
      if (this.currentForm(owner)) this.sendAsyncMessage(name, { epoch: owner.epoch, ...data });
    };
    this.scanner.watch(report => send("FormReport", { report }), box => send("FormField", { box }));
  }

  // The scanner keeps one submitted login for at most two minutes. Announce
  // it without values, and never carry it into another document.
  watchSubmits(owner) {
    owner.allows = () => this.currentForm(owner) === true;
    this.scanner.watchSubmits(({ id, source, remaining }) => {
      if (!owner.allows()) return this.scanner.drop(id);
      this.sendAsyncMessage("FormOffer", { epoch: owner.epoch, id, source, remaining });
    }, owner.allows);
  }

  // Only the parent sends this, after the owner confirmed the save.
  takeLogin(owner, { id, ticket, roles }) {
    const reply = { epoch: owner.epoch, ticket };
    const login = owner.allows && this.scanner.take(id, owner.allows);
    if (login) {
      const encoder = new TextEncoder();
      const name = encoder.encode(login.username);
      const password = encoder.encode(login.password);
      reply.lengths = [[roles[0], name.length], [roles[1], password.length]];
      reply.bytes = new Uint8Array(name.length + password.length);
      reply.bytes.set(name);
      reply.bytes.set(password, name.length);
      name.fill(0);
      password.fill(0);
    }
    // Unlike a query reply, this copies the bytes before it returns.
    try {
      this.sendAsyncMessage("FormLogin", reply);
    } finally {
      reply.bytes?.fill(0);
    }
  }

  // Retain a weak identity inside this document only. The parent learns
  // solely that a top-level login field has gained or lost focus.
  eligibleField(element) {
    return (
      !!element &&
      !this.browsingContext.parent &&
      element === this.document.activeElement &&
      element.namespaceURI === "http://www.w3.org/1999/xhtml" &&
      element.localName === "input" &&
      ["text", "email", "tel", "number", "password"].includes(element.type) &&
      !element.readOnly &&
      !element.disabled
    );
  }

  focusField(element) {
    this.field = null;
    if (this.eligibleField(element)) {
      this.fieldSerial = (this.fieldSerial ?? 0) + 1;
      this.field = new WeakRef(element);
    }
    this.sendAsyncMessage("SignInField", this.field ? this.fieldSerial : null);
  }

  acceptsField(field) {
    return (
      Number.isSafeInteger(field) &&
      field > 0 &&
      field === this.fieldSerial &&
      this.eligibleField(this.field?.deref())
    );
  }

  // Gecko remembers a field that was ever a password, also when its type
  // changed before we saw it. Remember the ones a page replaces ourselves.
  wasPassword(field) {
    if (field.type === "password" || field.hasBeenTypePassword)
      this.passwords.add(field);
    return this.passwords.has(field);
  }

  // A page can hide a selected field, or swap a password for a text field,
  // without an event. Watch only the fields that had focus and their parents.
  watchField(field) {
    const Observer = this.contentWindow?.MutationObserver;
    if (!Observer) return;
    this.fieldChanges ??= new Observer((changes) => {
      this.learnFields(changes);
      if (this.document?.hasFocus() && this.privateField(this.activeField()))
        this.sendAsyncMessage("Selection", "");
    });
    this.fieldChanges.observe(field, {
      attributes: true,
      attributeFilter: ["type", "autocomplete", "id", "name", "aria-label", "placeholder"],
    });
    if (field.parentNode)
      this.fieldChanges.observe(field.parentNode, { childList: true });
  }

  learnFields(changes) {
    const removed = new Map();
    const added = [];
    for (const { type, target, removedNodes, addedNodes } of changes) {
      if (type !== "childList") continue;
      for (const node of removedNodes) {
        if (node.localName !== "input" || !this.wasPassword(node)) continue;
        if (!removed.has(target)) removed.set(target, []);
        removed.get(target).push(node);
      }
      for (const node of addedNodes)
        if (node.localName === "input") added.push([target, node]);
    }
    for (const [target, node] of added) {
      const same = (old) =>
        ["id", "name", "value"].some((key) => old[key] && old[key] === node[key]);
      if (!removed.get(target)?.some(same)) continue;
      this.passwords.add(node);
      this.watchField(node);
    }
  }

  activeField() {
    let field = this.document.activeElement;
    for (;;) {
      const inner = (field?.openOrClosedShadowRoot ?? field?.shadowRoot)?.activeElement;
      if (!inner) return field;
      field = inner;
    }
  }

  privateField(field) {
    if (field?.localName !== "input" && field?.localName !== "textarea") return false;
    return (
      (field.localName === "input" && (this.privateFields || this.wasPassword(field))) ||
      hinted(field)
    );
  }

  selection() {
    // A selection event can come before the observer's own callback.
    const changes = this.fieldChanges?.takeRecords();
    if (changes?.length) this.learnFields(changes);
    const field = this.activeField();
    if (field?.localName === "input" || field?.localName === "textarea") {
      this.watchField(field);
      if (
        field.type === "file" ||
        this.privateField(field) ||
        field.selectionStart == null
      )
        return "";
      return field.value.slice(
        field.selectionStart,
        Math.min(field.selectionEnd, field.selectionStart + 3072),
      );
    }
    return this.contentWindow.getSelection().toString().slice(0, 3072);
  }

  handleEvent(event) {
    if (!this.document || !event.isTrusted) return;
    if (event.type === "pagehide") return this.stopForms();
    if (event.type === "blur" || event.type === "visibilitychange" || event.type === "focusout") {
      this.choice = this.writing = null;
      if (event.type !== "focusout") return;
    }
    // The compositor can start to move on its own after these.
    if (
      ["MozAfterPaint", "playing", "animationstart", "transitionstart"].includes(
        event.type,
      )
    ) {
      this.sendAsyncMessage("Paint");
      return;
    }
    if (event.type === "mousedown") {
      mellowWindowGrip(event, this.contentWindow, (x, y) => {
        this.sendAsyncMessage("WindowGrip", { x, y });
      });
    }
    if (event.type === "mousedown" || event.type === "keydown") {
      // MozAfterPaint comes a whole frame after the page has sent its answer
      // to the compositor. Announce that first answer as soon as it is sent.
      if (this.answering) return;
      this.answering = true;
      const win = this.contentWindow;
      win.requestAnimationFrame(() =>
        win.setTimeout(() => {
          this.answering = false;
          this.sendAsyncMessage("Paint");
        }),
      );
      return;
    }
    const element = event.composedTarget;
    if (event.type === "focusout") {
      this.focusField(null);
      return;
    }
    if (event.type === "focusin") this.focusField(element);
    const anchor = element?.closest?.("a[href],area[href]");
    const url = typeof anchor?.href === "string" ? anchor.href : "";
    switch (event.type) {
      case "DOMPopupBlocked": {
        const target = event.popupWindowURI?.spec;
        if (
          target?.length <= 8192 &&
          /^https?:\/\//i.test(target) &&
          this.contentWindow.navigator.userActivation.isActive
        )
          this.sendAsyncMessage("Open", { url: target, background: false });
        break;
      }
      case "click":
      case "auxclick": {
        if (
          event.defaultPreventedByContent ||
          event.button === 2 ||
          (event.type === "click" && event.button === 1)
        )
          return;
        const background = event.button === 1 || event.ctrlKey || event.metaKey;
        if (anchor && !/^https?:\/\//i.test(url)) {
          event.preventDefault();
          this.sendAsyncMessage("Refused");
        } else if (
          anchor &&
          (background || event.shiftKey || anchor.target === "_blank")
        ) {
          event.preventDefault();
          if (url.length <= 8192)
            this.sendAsyncMessage("Open", {
              url,
              background: background && !event.shiftKey,
            });
        }
        break;
      }
      case "contextmenu": {
        if (event.defaultPrevented) return;
        event.preventDefault();
        const editable =
          element?.isContentEditable || !!element?.closest?.("input,textarea");
        this.sendAsyncMessage("Context", {
          url: url.length <= 8192 ? url : "",
          editable,
          selection: !!this.selection(),
        });
        break;
      }
      case "mouseover": {
        const cursor = this.contentWindow.getComputedStyle(element).cursor;
        this.sendAsyncMessage("Hover", {
          url: url.length <= 8192 ? url : "",
          cursor: cursor.length < 30 ? cursor : "",
        });
        break;
      }
      case "focusin":
      case "input":
      case "select":
      case "selectionchange":
        if (event.type === "input") this.sendAsyncMessage("Edited");
        if (this.document.hasFocus())
          this.sendAsyncMessage("Selection", this.selection());
        break;
    }
  }

  didDestroy() {
    this.stopForms();
    this.fieldChanges?.disconnect();
    this.cancelPaint?.();
    this.pending = null;
  }

  // Gecko starts to suppress painting along with the first layout. Look for
  // that layout without causing it. A loaded page may hide its root.
  laidOut(windowUtils) {
    const root = this.document.documentElement;
    return (
      this.document.readyState !== "loading" ||
      (!!root && windowUtils.getBoundsWithoutFlushing(root).width > 0)
    );
  }

  receiveMessage({ name, data }) {
    if (name.startsWith("Form")) return this.formMessage(name, data);
    if (name === "CancelKeyboard") this.pending = null;
    if (name === "Keyboard") return deliverKey(this, data);
    if (name === "SignIn") {
      if (!data.field || !this.acceptsField(data.field))
        return data.action?.Key?.down === false;
      return deliverKey(this, data.action, data.field);
    }
    if (name === "AccessibleFocus") {
      // If accessibility started after autofocus, the parent can miss the
      // initial event. Return just Gecko's internal accessible identifier
      // over the actor channel, never a selector, page text or field value.
      if (!this.manager.isCurrentGlobal || this.browsingContext.parent)
        return null;
      let target = this.document.activeElement;
      while (target?.shadowRoot?.activeElement)
        target = target.shadowRoot.activeElement;
      if (!target || target === this.document.body) return null;
      const service = Cc["@mozilla.org/accessibilityService;1"].getService(
        Ci.nsIAccessibilityService,
      );
      return service.getAccessibleFor(target)?.uniqueID ?? null;
    }
    if (name === "ComparisonTarget") {
      if (!this.manager.isCurrentGlobal) return null;
      const context = BrowsingContext.get(data.context);
      const doc =
        context === this.browsingContext
          ? this.document
          : context?.docShell?.domWindow?.document;
      if (!doc) return null;
      let memory = memories.get(doc);
      if (!memory) memories.set(doc, (memory = { frames: true }));
      const answer = () => {
        if (!this.manager.isCurrentGlobal) return null;
        const reply = mellowTarget(doc, data.probe, undefined, memory);
        return {
          reply,
          frame: reply?.frame ? (memory.frame?.browsingContext?.id ?? null) : null,
        };
      };
      return /^(?:Scroll|Measure|Align)/.test(data.probe.purpose)
        ? scrolled(doc.defaultView).then(answer)
        : answer();
    }
    if (name === "InspectTarget") {
      const element = this.document.elementFromPoint(...data);
      if (!element) return null;
      const { ContentDOMReference } = ChromeUtils.importESModule(
        "resource://gre/modules/ContentDOMReference.sys.mjs",
      );
      return ContentDOMReference.get(element);
    }
    if (name === "Painted") {
      this.cancelPaint?.();
      if (!this.manager.isCurrentGlobal || this.browsingContext.parent)
        return false;
      const win = this.contentWindow;
      return new Promise((resolve) => {
        let target;
        const root = win.windowRoot;
        const complete = (ok) => {
          if (this.cancelPaint !== cancel) return;
          this.cancelPaint = null;
          try {
            root.removeEventListener("MozAfterPaint", painted, true);
            win.clearTimeout(timer);
            win.cancelAnimationFrame(frame);
          } catch {
            // The old window can disappear during actor shutdown.
            ok = false;
          }
          resolve(ok);
        };
        const painted = (event) => {
          if (
            event.isTrusted &&
            event.target === win &&
            event.transactionId >= target
          )
            complete(true);
        };
        const cancel = () => complete(false);
        this.cancelPaint = cancel;
        const timer = win.setTimeout(cancel, 800);
        const frame = win.requestAnimationFrame(() => {
          if (this.cancelPaint !== cancel) return;
          const utils = win.windowUtils;
          utils.updateLayerTree();
          if (!utils.isMozAfterPaintPending) return complete(true);
          target = utils.lastTransactionId;
          root.addEventListener("MozAfterPaint", painted, true);
        });
      });
    }
    if (name === "Flushed") {
      // Send the current page to the compositor now. Reading back waits for
      // everything that was sent, so there is no need to see it composited.
      if (!this.manager.isCurrentGlobal || this.browsingContext.parent)
        return false;
      const utils = this.contentWindow.windowUtils;
      utils.updateLayerTree();
      return !utils.paintingSuppressed;
    }
    if (name === "Viewport") {
      const { innerWidth, innerHeight, devicePixelRatio, windowUtils } =
        this.contentWindow;
      return [
        innerWidth,
        innerHeight,
        devicePixelRatio,
        windowUtils.paintingSuppressed || !this.laidOut(windowUtils),
      ];
    }
    if (name === "Pulse") return true;
    if (name === "IsGet") {
      // The actor follows this document, including its time in the page
      // cache. An inline history rewrite can ask again before the reply.
      if (data?.localReload) this.localReload = true;
      if (this.localReload) return false;
      try {
        const channel =
          this.browsingContext.docShell.currentDocumentChannel.QueryInterface(
            Ci.nsIHttpChannel,
          );
        // A 302 or 303 can turn a form POST into a GET. A redirected
        // submission no longer proves the initiating method.
        const info = channel.loadInfo;
        return (
          channel.requestMethod === "GET" &&
          (!info.isFormSubmission || info.redirectChain.length === 0)
        );
      } catch {
        return false;
      }
    }
    return false;
  }
}
