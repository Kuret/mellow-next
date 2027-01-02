// The shell still requires a matching physical press and a drag. A renderer
// can only describe the empty space under a trusted primary-button press.
function mellowWindowGrip(e, win, report) {
  if (!e.isTrusted || e.button !== 0 || e.buttons !== 1 || e.detail !== 1 ||
      e.altKey || e.ctrlKey || e.metaKey || e.shiftKey || e.defaultPrevented ||
      win !== win.top || e.clientY < 0 || e.clientY > win.innerHeight / 5) return;
  const doc = win.document, root = doc.documentElement;
  const x = e.clientX, y = e.clientY;
  if (doc.fullscreenElement || doc.pointerLockElement || !root ||
      x < 0 || x >= root.clientWidth || y >= root.clientHeight ||
      e.originalTarget?.isNativeAnonymous) return;
  const path = e.composedPath();
  const target = path[0];
  if (!target || target.ownerDocument !== doc || target.nodeType !== 1) return;
  const header = path.some(n => n.localName === "nav" || n.localName === "header");
  // A short viewport can have a second navigation row below the top tenth.
  if (y > win.innerHeight / 10) {
    if (y > 96) return;
    if (!header) {
      const box = target.getBoundingClientRect();
      if (target === root || target === doc.body || box.height > 96 ||
          box.width < win.innerWidth / 2) return;
    }
  }
  // Some navigation bars stretch each link over the entire height of the
  // row. Allow a drag above or below a plain label, never on its text.
  const link = target.localName === "a";
  if (link) {
    if (!header || !target.href || target.childElementCount ||
        !target.textContent.trim() || target.matches("[draggable],[download]") ||
        !/^(link|menuitem)?$/i.test(target.getAttribute("role") || "")) return;
    const label = doc.createRange();
    label.selectNodeContents(target);
    const lines = label.getClientRects();
    if (!lines.length) return;
    for (const b of lines) {
      if (y >= b.top - 2 && y <= b.bottom + 2) return;
    }
  }
  const bar = header && path.find(n =>
    ["menu", "ul", "nav", "div"].includes(n.localName) &&
    n.getAttribute("role")?.toLowerCase() === "menubar");
  const menuSpace = bar && (link || target === bar);
  for (const n of path) {
    if (n.nodeType !== 1) continue;
    const padding = link && n === target;
    if (n.isContentEditable || n.onclick || n.onmousedown ||
        n.onpointerdown || n.shadowRoot ||
        (n.localName.includes("-") && !menuSpace) ||
        n.matches("[aria-haspopup],[aria-pressed],[aria-expanded]") ||
        (!padding && (n.draggable || (n.tabIndex >= 0 && n !== root && n !== doc.body) ||
          n.matches("a,area,button,input,textarea,select,option,label,summary,iframe,object,embed,img,svg,video,audio,canvas") ||
          (!(menuSpace && n === bar) && /^(button|checkbox|combobox|grid|link|listbox|menu.*|option|radio|scrollbar|searchbox|slider|spinbutton|switch|tab|textbox|toolbar|tree.*)$/i.test(n.getAttribute("role") || ""))))) return;
    const cursor = win.getComputedStyle(n).cursor;
    if (cursor !== "auto" && cursor !== "default" && !(padding && cursor === "pointer")) return;
  }
  // A text node can have the same block element as the spare space beside it.
  if (win.getComputedStyle(target).userSelect !== "none") {
    const pos = doc.caretPositionFromPoint?.(x, y);
    const range = pos ? null : doc.caretRangeFromPoint?.(x, y);
    const node = pos?.offsetNode ?? range?.startContainer;
    if (node?.nodeType === 3) {
      const r = doc.createRange();
      const i = pos?.offset ?? range.startOffset;
      r.setStart(node, Math.max(0, i - 1));
      r.setEnd(node, Math.min(node.length, i + 1));
      for (const b of r.getClientRects()) {
        if (x >= b.left && x <= b.right && y >= b.top && y <= b.bottom) return;
      }
    }
  }
  const u = Math.round(x * 10000 / win.innerWidth);
  const v = Math.round(y * 10000 / win.innerHeight);
  win.setTimeout(() => {
    if (!e.defaultPrevented && target.isConnected && !doc.fullscreenElement &&
        !doc.pointerLockElement && !target.hasPointerCapture?.(1)) {
      // Keep the synthetic release outside the viewport from selecting the
      // whole header. The ordinary click still goes to the link.
      const block = event => event.preventDefault();
      const end = () => {
        for (const name of ["mouseup", "mousedown", "blur"])
          win.removeEventListener(name, end, true);
        win.removeEventListener("dragstart", block, true);
        win.removeEventListener("selectstart", block, true);
        win.clearTimeout(timer);
      };
      for (const name of ["mouseup", "mousedown", "blur"])
        win.addEventListener(name, end, true);
      win.addEventListener("dragstart", block, true);
      win.addEventListener("selectstart", block, true);
      const timer = win.setTimeout(end, 2000);
      report(u, v);
    }
  }, 0);
}
