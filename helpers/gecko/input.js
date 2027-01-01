// The shell counts this many pixels for one line of a mouse wheel.
const LINE = 40;

function makeInput(view, protection, tools, beforeDispatch) {
  let x = 0;
  let y = 0;
  let local = [0, 0];
  let buttons = 0;
  let hovering = "";
  let permittedUntil = 0;
  let contextUntil = 0;
  let hover = "";
  let selection = "";
  let cursor = "Default";
  let composing = null;
  let delivery = null;
  let field = null;
  let nextField = 0;
  let committedDocument = null;

  // Back can restore a whole document without another input event.
  // Keep only its top-level window ID, even for an edit in a subframe.
  const drafts = new Set();
  function edited(source) {
    const id = source?.topWindowContext?.innerWindowId;
    if (
      !source?.isCurrentGlobal ||
      !source.isActiveInTab ||
      !id ||
      id !== browser.browsingContext?.currentWindowGlobal?.innerWindowId
    )
      return;
    drafts.delete(id);
    drafts.add(id);
    if (drafts.size > 128) drafts.delete(drafts.values().next().value);
    // An early edit waits for the method query and Address.
    if (id === committedDocument) emit("Edited");
  }

  // Autofocus can precede the reply to the parent’s IsGet query. Retain
  // that focus, but never offer its handle to the previous address.
  function publishField() {
    if (
      !field ||
      field.id ||
      committedDocument == null ||
      field.owner !== browser.browsingContext.currentWindowGlobal ||
      field.owner.innerWindowId !== committedDocument ||
      nextField >= 0xffffffff
    )
      return;
    field.id = ++nextField;
    emit({ SignInField: field.id });
  }
  function clearField() {
    if (field?.id) emit({ SignInField: null });
    field = null;
  }
  async function deliver(
    actor,
    action,
    endingComposition = false,
    guarded = null,
  ) {
    const request = (delivery = { actor });
    try {
      const accepted = guarded
        ? await actor.sendQuery("SignIn", { field: guarded.local, action })
        : await actor.sendQuery("Keyboard", action);
      // A pending commit still needs cancellation if focus moves. A
      // reply after cancellation must never clear a newer preedit.
      if (accepted && delivery === request && endingComposition)
        composing = null;
      return accepted;
    } finally {
      if (delivery === request) delivery = null;
    }
  }
  function cancelComposition() {
    const target = composing;
    composing = null;
    if (target?.isCurrentGlobal)
      target
        .getActor("Mellow")
        .sendAsyncMessage("Keyboard", "CancelComposition");
  }
  function composition(action, guarded) {
    const root = browser.browsingContext;
    const focused = Services.focus.focusedContentBrowsingContext;
    const target = (focused?.top === root ? focused : root)
      ?.currentWindowGlobal;
    if (action.Compose?.initial) {
      cancelComposition();
      if (
        !tools.focused &&
        view.active === browser &&
        web(target?.documentURI?.spec)
      )
        composing = target;
    }
    if (
      !composing ||
      target !== composing ||
      !target.isCurrentGlobal ||
      tools.focused ||
      view.active !== browser
    )
      return cancelComposition();
    return deliver(target.getActor("Mellow"), action, !action.Compose, guarded);
  }
  const { listenToPage } = ChromeUtils.importESModule(
    "chrome://browser/content/MellowParent.sys.mjs",
  );
  listenToPage(browser, (host, name, data, source) => {
    if (closed || host !== browser || host !== gBrowser.selectedBrowser) return;
    if (name === "SignInField") {
      if (
        source === browser.browsingContext.currentWindowGlobal &&
        Number.isSafeInteger(data) &&
        data > 0 &&
        nextField < 0xffffffff
      ) {
        if (field?.owner !== source) clearField();
        field = { owner: source, local: data, id: 0 };
        publishField();
      } else clearField();
    } else if (name === "Paint") {
      view.invalidate();
    } else if (name === "Open" && performance.now() < permittedUntil) {
      permittedUntil = 0;
      if (web(data?.url))
        emit({ Open: { url: data.url, background: data.background === true } });
      else emit("Refused");
    } else if (name === "Context" && performance.now() < contextUntil) {
      contextUntil = 0;
      emit({
        Context: {
          x: Math.round(local[0]),
          y: Math.round(local[1]),
          link: web(data?.url) ? data.url : "",
          editable: data?.editable === true,
          selection: data?.selection === true,
        },
      });
    } else if (name === "CompositionBounds" && composing?.isCurrentGlobal) {
      const rect = view.compositionBounds(data);
      if (rect) emit({ CompositionBounds: rect });
    } else if (name === "Edited") {
      edited(source);
    } else if (name === "Refused") {
      emit("Refused");
    } else if (
      name === "Selection" &&
      typeof data === "string" &&
      data !== selection &&
      encode.encode(data).length <= 12288
    ) {
      selection = data;
      emit({ Selection: data });
    } else if (name === "Hover") {
      const url = web(data?.url) ? data.url : "";
      if (url !== hover) {
        hover = url;
        emit({ Hover: url });
      }
      const next =
        new Map([
          ["pointer", "Hand"],
          ["text", "Text"],
          ["grab", "Grab"],
          ["grabbing", "Grabbing"],
          ["crosshair", "Cross"],
          ["ew-resize", "Horizontal"],
          ["ns-resize", "Vertical"],
          ["not-allowed", "Forbidden"],
        ]).get(data?.cursor) ?? (url ? "Hand" : "Default");
      if (cursor !== next) {
        cursor = next;
        emit({ Cursor: cursor });
      }
    }
  });
  function mouse(type, button = 0, clickCount = 0, modifiers = 0, done) {
    const rect = view.active.getBoundingClientRect();
    const flags =
      (modifiers & 8 ? 1 : 0) |
      (modifiers & 4 ? 2 : 0) |
      (modifiers & 2 ? 4 : 0) |
      (modifiers & 128 ? 8 : 0);
    window.synthesizeMouseEvent(
      type,
      rect.left + x,
      rect.top + y,
      {
        button,
        buttons,
        clickCount,
        modifiers: flags,
        inputSource: MouseEvent.MOZ_SOURCE_MOUSE,
      },
      { isDOMEventSynthesized: true, isWidgetEventSynthesized: false },
      done,
    );
  }
  // Scroll in Gecko's compositor, as a real mouse would. It can move while
  // the page's own scripts are busy. Presses keep the direct route. Gecko can
  // lose one that goes through the compositor right after a page has opened.
  const route = view.composited
    ? Ci.nsIDOMWindowUtils.WHEEL_EVENT_ASYNC_ENABLED
    : 0;
  const dispatch = {
    pointer(input) {
      if (input.Motion) {
        local = input.Motion;
        [x, y] = view.point(...local);
        if (!tools.motion(y, buttons) && !view.menu.motion(x, y)) {
          // The shell repeats the position before each press. Gecko holds a
          // move until the next frame, and the press would wait behind it.
          const spot = x + "," + y + "," + buttons;
          if (spot !== hovering) mouse("mousemove");
          hovering = spot;
        } else hovering = "";
      } else if (input.Scroll) {
        const [dx, dy] = input.Scroll;
        if (view.menu.scroll(dy)) return view.wake();
        const rect = view.active.getBoundingClientRect();
        window.windowUtils.sendWheelEvent(
          rect.left + x,
          rect.top + y,
          dx,
          dy,
          0,
          WheelEvent.DOM_DELTA_PIXEL,
          0,
          0,
          0,
          1 | route,
        );
      } else if (input.Wheel) {
        // Gecko only animates distances given in lines. A wheel notch in
        // pixels would jump. A line is LINE pixels in every scroll area.
        const [dx, dy] = input.Wheel;
        if (view.menu.scroll(dy)) return view.wake();
        const rect = view.active.getBoundingClientRect();
        window.windowUtils.sendWheelEvent(
          rect.left + x,
          rect.top + y,
          dx / LINE,
          dy / LINE,
          0,
          WheelEvent.DOM_DELTA_LINE,
          0,
          Math.trunc(dx / LINE),
          Math.trunc(dy / LINE),
          route,
        );
      }
      view.wake(!input.Motion);
    },
    web(action) {
      let guarded = null;
      if (action.SignIn) {
        const request = action.SignIn;
        const root = browser.browsingContext;
        const focused = Services.focus.focusedContentBrowsingContext;
        if (
          !field?.id ||
          field.id !== request.field ||
          field.owner !== root.currentWindowGlobal ||
          (focused?.top === root && focused !== root) ||
          tools.focused ||
          view.active !== browser
        )
          return Promise.resolve(request.action.Key?.down === false);
        guarded = field;
        action = request.action;
        if (typeof action.Paste === "string") action = { Text: action.Paste };
        if (
          !action.Key &&
          typeof action.Text !== "string" &&
          !action.Edit &&
          !action.Compose &&
          !action.CommitComposition &&
          action !== "FinishComposition"
        )
          return Promise.resolve(false);
        beforeDispatch(action);
      }
      if (
        action.Compose ||
        action.CommitComposition ||
        action === "FinishComposition" ||
        action === "CancelComposition"
      )
        return composition(action, guarded);
      if (
        action.Focus === false ||
        action.Click?.down ||
        action.Edit ||
        action.Text
      )
        cancelComposition();
      if (view.menu.control(action, x, y)) {
        buttons = 0;
        return;
      }
      if (action.Focus && !tools.focused) {
        if (attached) window.focus();
        view.active.focus();
      } else if (action.Key || action.Text) {
        if (tools.keys(action)) return;
        const root = view.active.browsingContext;
        const focused = Services.focus.focusedContentBrowsingContext;
        // The global focus manager can still point at an earlier window
        // on the first key after a pane switch. Never send input there.
        const target = focused?.top === root ? focused : root;
        const url = target.currentWindowGlobal?.documentURI?.spec;
        const popup = view.active !== browser;
        const picker = !popup && target !== target.top && protection.frame(url);
        const addon = popup || picker;
        const allowed = popup
          ? view.origin && url?.startsWith(view.origin)
          : picker || web(url);
        if (target.top === view.active.browsingContext && allowed) {
          // A focused web link activated with Enter has the same one-shot
          // ability to open a tab as a click. Text and add-on keys never do.
          const key = action.Key;
          if (
            !addon &&
            key?.down &&
            key.code === 13 &&
            !(key.modifiers & (4 | 8 | 128))
          )
            permittedUntil = performance.now() + 900;
          return deliver(
            target.currentWindowGlobal.getActor(
              addon ? "MellowAddon" : "Mellow",
            ),
            action,
            false,
            guarded,
          );
        }
      } else if (action.Click) {
        if (tools.click(y, action.Click)) return;
        const { button, down, count, modifiers } = action.Click;
        const number = { Left: 0, Middle: 1, Right: 2 }[button];
        const bit = [1, 4, 2][number];
        buttons = down ? buttons | bit : buttons & ~bit;
        if (!tools.focused) {
          if (down) {
            if (attached) window.focus();
            view.active.focus();
          } else if (number === 2) contextUntil = performance.now() + 900;
          else permittedUntil = performance.now() + 900;
        } else {
          contextUntil = permittedUntil = 0;
        }
        return new Promise((done) => {
          mouse(down ? "mousedown" : "mouseup", number, count, modifiers, done);
          if (!down && number === 2)
            mouse("contextmenu", number, count, modifiers);
        });
      } else if (action.Edit) {
        const cmd = {
          SelectAll: "selectAll",
          Copy: "copy",
          Cut: "cut",
          Undo: "undo",
          Redo: "redo",
        }[action.Edit];
        if (cmd) goDoCommand("cmd_" + cmd);
      } else if (action === "Leave") {
        tools.leave();
        hover = "";
        x = y = -1;
        hovering = "";
        mouse("mousemove");
      }
    },
  };
  function resetInput() {
    if (delivery) {
      // A child can be waiting for Wayland focus. Don't let a later
      // keyboard.enter resurrect an edit from a hidden or replaced pane.
      const { actor } = delivery;
      delivery = null;
      try {
        actor.sendAsyncMessage("CancelKeyboard");
      } catch {
        // An actor destroyed by a navigation has no pending target.
      }
    }
    buttons = 0;
    hovering = "";
    permittedUntil = contextUntil = 0;
    cancelComposition();
  }
  function cancel() {
    order.clear();
    resetInput();
  }
  const order = orderedInput(
    () => (closed ? null : view.active?.browsingContext?.currentWindowGlobal),
    (action) => {
      if (action.Motion || action.Scroll || action.Wheel)
        return dispatch.pointer(action);
      if (view.active === browser) beforeDispatch(action);
      return dispatch.web(action);
    },
    () => {
      resetInput();
      emit("InputInterrupted");
    },
  );
  return {
    cancel,
    setDialog(open) {
      order.setDialog(open);
      if (open) resetInput();
    },
    loadStarted() {
      // A refused download can report STATE_START after the next click.
      // Revoke link privileges immediately. The queue is already bound to
      // the document, and a real navigation cancels it at location change.
      permittedUntil = contextUntil = 0;
    },
    edited,
    committed(windowId) {
      committedDocument = windowId;
      if (drafts.has(windowId)) emit("Edited");
      publishField();
    },
    reset() {
      cancel();
      committedDocument = null;
      if (
        field?.id ||
        field?.owner !== browser.browsingContext.currentWindowGlobal
      )
        clearField();
      view.menu.hide();
      selection = hover = "";
      cursor = "Default";
      emit({ Cursor: "Default" });
    },
    // A linked comparison passes every scroll on as a distance in pixels. Only
    // a wheel moves by whole lines, so animate that in the leading pane too. A
    // pane that follows gets bound input. It is lined up with a jump, and an
    // animation would go on from there and end too far.
    pointer(action) {
      const lines = action.Scroll?.every((distance) => distance % LINE === 0);
      order.push(comparable && lines ? { Wheel: action.Scroll } : action);
    },
    // Ask about the page once it has handled the input before this.
    ask: (question, drop) => order.push({ Ask: question }, null, drop),
    // Each step checks the page again when its turn comes.
    bound(steps, holds, drop) {
      let dropped = false;
      const guard = (action) => {
        if (dropped || !holds()) return false;
        if (!action.Key && typeof action.Text !== "string") return true;
        const root = browser.browsingContext;
        const focused = Services.focus.focusedContentBrowsingContext;
        return holds(focused?.top === root ? focused : root);
      };
      const refuse = () => {
        buttons = 0;
        if (!dropped) drop();
        dropped = true;
      };
      for (const step of steps) {
        let action = step.Act ?? step;
        if (action.Focus === true) {
          if (holds()) dispatch.web(action);
          continue;
        }
        if (typeof action.Paste === "string") action = { Text: action.Paste };
        order.push(action, guard, refuse);
      }
    },
    web(action) {
      if (typeof action.Focus === "boolean") {
        if (!action.Focus) cancel();
        dispatch.web(action);
        return;
      }
      order.push(action);
    },
  };
}
