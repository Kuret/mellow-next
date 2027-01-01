// Mouse events travel through Gecko's native input queue. Synthetic keyboard
// events travel through a window actor at a different priority. A burst of
// clicks can otherwise move focus past one or more edits in the actor queue.
function orderedInput(target, send, interrupt) {
  const backlog = [];
  let active = null;
  let needsClick = false;
  let dialog = false;
  const now = () => performance.now();
  const limit = 700;
  const maxAge = 2000;

  function discard() {
    if (active) window.clearTimeout(active.timer);
    active = null;
    for (const item of backlog.splice(0)) item.drop?.();
  }

  function clear() {
    discard();
    needsClick = false;
  }

  function setDialog(open) {
    // prompt() holds the key or mouse callback until the user answers.
    // Drop that transaction and queued input, keeping the guard from any
    // earlier real stall. No input captured by the prompt may leak through.
    dialog = open;
    if (open) discard();
  }

  function stop() {
    clear();
    needsClick = true;
    interrupt();
  }

  function pump() {
    while (backlog.length) {
      // The native mouse queue preserves its own order. Keep a press
      // paired with its release, even when a page blocks on pointerdown.
      // Only a later keyboard action has to wait for the last click.
      const next = backlog[0].action;
      if (
        active &&
        !(active.action.Click && (next.Motion || next.Click || next.Scroll || next.Wheel))
      )
        return;
      const item = backlog.shift();
      if (item.owner !== target()) {
        item.drop?.();
        clear();
        return;
      }
      // A question waits for the input before it. Nothing waits for it.
      if (item.action.Ask) {
        item.action.Ask();
        continue;
      }
      // Linked input is for the document that was asked, and only for that.
      if (item.guard && !item.guard(item.action)) {
        item.drop?.();
        continue;
      }
      if (now() - item.start >= maxAge) return stop();
      const deadline = Math.min(now() + limit, item.start + maxAge);
      let result;
      try {
        result = send(item.action);
      } catch {
        return stop();
      }
      if (!result?.then) continue;

      if (active) window.clearTimeout(active.timer);
      active = item;
      function complete(ok) {
        if (active !== item) return;
        window.clearTimeout(item.timer);
        active = null;
        if (item.owner !== target()) return clear();
        if (ok === false || now() >= deadline) return stop();
        pump();
      }
      item.timer = window.setTimeout(
        () => complete(false),
        Math.max(0, deadline - now()),
      );
      result.then(complete, () => complete(false));
    }
  }

  function push(action, guard = null, drop = null) {
    if (dialog) return drop?.();
    const owner = target();
    if (!owner) {
      drop?.();
      return clear();
    }
    if (active && active.owner !== owner) clear();
    if (needsClick && !action.Ask) {
      if (action.Click?.down) needsClick = false;
      else if (
        !action.Motion &&
        !action.Scroll &&
        !action.Wheel &&
        action !== "Leave"
      )
        return drop?.();
    }
    const last = backlog.at(-1);
    if (action.Motion && last?.action.Motion && !guard && !last.guard) {
      last.action = action;
      return;
    }
    if (backlog.length >= 128) {
      drop?.();
      return stop();
    }
    backlog.push({ owner, action, start: now(), guard, drop });
    pump();
  }
  return { push, clear, setDialog };
}
