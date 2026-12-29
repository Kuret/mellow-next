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
    backlog.length = 0;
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
        !(active.action.Click && (next.Motion || next.Click || next.Scroll))
      )
        return;
      const item = backlog.shift();
      if (item.owner !== target()) {
        clear();
        return;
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

  function push(action) {
    if (dialog) return;
    const owner = target();
    if (!owner) return clear();
    if (active && active.owner !== owner) clear();
    if (needsClick) {
      if (action.Click?.down) needsClick = false;
      else if (!action.Motion && !action.Scroll && action !== "Leave") return;
    }
    const last = backlog.at(-1);
    if (action.Motion && last?.action.Motion) {
      last.action = action;
      return;
    }
    if (backlog.length >= 128) return stop();
    backlog.push({ owner, action, start: now() });
    pump();
  }
  return { push, clear, setDialog };
}
