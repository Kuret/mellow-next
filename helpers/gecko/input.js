function makeInput(view) {
  let x = 0;
  let y = 0;
  let buttons = 0;
  function mouse(type, button = 0, clickCount = 0, modifiers = 0) {
    const rect = browser.getBoundingClientRect();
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
    );
  }
  return {
    pointer(input) {
      if (input.Motion) {
        [x, y] = input.Motion;
        mouse("mousemove");
      } else if (input.Scroll) {
        const [dx, dy] = input.Scroll;
        const rect = browser.getBoundingClientRect();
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
          1,
        );
      }
      view.wake();
    },
    web(action) {
      if (action.Focus) browser.focus();
      else if (action.Key || action.Text) {
        const target =
          Services.focus.focusedContentBrowsingContext ??
          browser.browsingContext;
        if (
          target.top === browser.browsingContext &&
          web(target.currentWindowGlobal?.documentURI?.spec)
        ) {
          target.currentWindowGlobal
            .getActor("Mellow")
            .sendAsyncMessage("Keyboard", action);
        }
      } else if (action.Click) {
        const { button, down, count, modifiers } = action.Click;
        const number = { Left: 0, Middle: 1, Right: 2 }[button];
        const bit = [1, 4, 2][number];
        buttons = down ? buttons | bit : buttons & ~bit;
        if (down) browser.focus();
        mouse(down ? "mousedown" : "mouseup", number, count, modifiers);
        if (!down && number === 2)
          mouse("contextmenu", number, count, modifiers);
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
        x = y = -1;
        mouse("mousemove");
      }
    },
  };
}
