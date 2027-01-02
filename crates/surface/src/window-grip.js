// The shell still requires a matching physical press and a drag. A renderer
// can only describe the empty space under a trusted primary-button press.
function mellowWindowGrip(e, win, report) {
  if (!e.isTrusted || e.button !== 0 || e.buttons !== 1 || e.detail !== 1 ||
      e.altKey || e.ctrlKey || e.metaKey || e.shiftKey || e.defaultPrevented ||
      win !== win.top || e.clientY < 0 || e.clientY > win.innerHeight / 10) return;
  const doc = win.document, root = doc.documentElement;
  const x = e.clientX, y = e.clientY;
  if (doc.fullscreenElement || doc.pointerLockElement || !root ||
      x < 0 || x >= root.clientWidth || y >= root.clientHeight ||
      e.originalTarget?.isNativeAnonymous) return;
  const path = e.composedPath();
  const target = path[0];
  if (!target || target.ownerDocument !== doc || target.nodeType !== 1) return;
  // A navigation bar can stretch past its last item. Only a direct hit on
  // its background may pass through a noninteractive custom wrapper.
  const menuSpace = target.getAttribute("role")?.toLowerCase() === "menubar" &&
    ["menu", "ul", "nav", "div"].includes(target.localName) &&
    path.some(n => n.localName === "nav" || n.localName === "header");
  for (const n of path) {
    if (n.nodeType !== 1) continue;
    if (n.isContentEditable || n.draggable || n.onclick || n.onmousedown ||
        n.onpointerdown || n.shadowRoot ||
        (n.localName.includes("-") && !menuSpace) ||
        (n.tabIndex >= 0 && n !== root && n !== doc.body) ||
        n.matches("a,area,button,input,textarea,select,option,label,summary,iframe,object,embed,img,svg,video,audio,canvas,[aria-haspopup],[aria-pressed],[aria-expanded]") ||
        (!(menuSpace && n === target) && /^(button|checkbox|combobox|grid|link|listbox|menu.*|option|radio|scrollbar|searchbox|slider|spinbutton|switch|tab|textbox|toolbar|tree.*)$/i.test(n.getAttribute("role") || ""))) return;
    if (!["auto", "default"].includes(win.getComputedStyle(n).cursor)) return;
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
        !doc.pointerLockElement && !target.hasPointerCapture?.(1)) report(u, v);
  }, 0);
}
