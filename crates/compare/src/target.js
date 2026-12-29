// Also embedded in the CEF renderer and the Gecko content actor. Keep the
// input numeric and the result free of page text, URLs and DOM references.
function mellowTarget(doc, query, guidePort) {
  const { id, purpose, at, expected } = query;
  const fail = (Err) => ({ id, result: { Err } });
  try {
    const view = doc.defaultView;
    if (
      !view ||
      view.top !== view ||
      doc.readyState === "loading" ||
      // Only the native Ladybird test helper supplies this third argument.
      // Its entire document is compiled into the binary.
      (guidePort === undefined
        ? !/^https?:/.test(doc.URL)
        : doc.URL !== "about:srcdoc" ||
          !Number.isInteger(guidePort) ||
          guidePort < 1 ||
          guidePort === 80 ||
          guidePort > 65535)
    )
      return fail("Page");

    // Report layout pixels, including any classic scrollbars. This is the
    // size a responsive layout sees, even when engine zoom is quantized.
    if (purpose === "Viewport") {
      // In Gecko the privileged actor sees fractional CSS pixels even
      // when the page itself sees rounded integers.
      const width = Math.round(view.innerWidth);
      const height = Math.round(view.innerHeight);
      if (!(width > 0 && width <= 65535 && height > 0 && height <= 65535))
        return fail("Layout");
      return { id, viewport: { width, height } };
    }

    // Two small comparison checksums. These are transient equality hints.
    // The calling app must still check the committed URL of each live view.
    function fingerprint(value) {
      let a = 2166136261,
        b = 5381;
      for (let i = 0; i < value.length; i++) {
        const c = value.charCodeAt(i);
        a = Math.imul(a ^ c, 16777619);
        b = Math.imul(b, 33) ^ c;
      }
      return [a >>> 0, b >>> 0];
    }
    const equal = (a, b) => a[0] === b[0] && a[1] === b[1];
    // The local guide in the other engines has this exact URL. Keep
    // different runs, ports and paths distinct even on a compiled page.
    const page = fingerprint(
      guidePort === undefined
        ? doc.URL
        : "http://127.0.0.1:" + guidePort + "/case/guide",
    );
    if (expected && !equal(page, expected.page)) return fail("Page");

    const keyboard = purpose === "Keyboard";
    const align = purpose === "AlignX" || purpose === "AlignY";
    const scrolling = align || purpose === "ScrollX" || purpose === "ScrollY";
    const horizontal = purpose === "ScrollX" || purpose === "AlignX";
    const root = doc.scrollingElement || doc.documentElement;
    const viewport = view.visualViewport;
    const width = viewport?.width || view.innerWidth;
    const height = viewport?.height || view.innerHeight;
    const left = viewport?.offsetLeft || 0,
      top = viewport?.offsetTop || 0;
    if (!(width > 0 && height > 0)) return fail("Layout");
    const fraction = (v) => Math.round(Math.max(0, Math.min(1, v)) * 65535);
    // Input covers the whole pane, including any classic scrollbars. The
    // visual viewport excludes those gutters. Keep fractional CSS extents
    // and a pinched viewport intact, and never map a gutter onto a control.
    const unpinched = viewport?.scale === 1 && !left && !top;
    const span = (visible, full) =>
      unpinched && full > visible + 1 ? full : visible;
    const paneWidth = span(width, view.innerWidth);
    const paneHeight = span(height, view.innerHeight);
    const xs = (v) => left + Math.min(paneWidth - 0.5, (v / 65535) * paneWidth);
    const ys = (v) => top + Math.min(paneHeight - 0.5, (v / 65535) * paneHeight);
    const blocked =
      "iframe,frame,embed,object,portal,textarea,select,option,dialog,[popover],video,audio,[contenteditable]:not([contenteditable=false]),[role=textbox],[role=combobox],[role=searchbox],[role=spinbutton],[role=dialog],[role=alertdialog],[aria-disabled=true],[inert]";
    const control =
      "a,area,input,button,summary,[role],[tabindex],[draggable=true]";
    function bounds(el) {
      if (el === root && scrolling) return { left, top, width, height };
      const box = el.getBoundingClientRect();
      // Different list lengths put the same fraction of a tall background
      // outside a peer's scroller. Hover over the visible part instead.
      // Keep the full target for buttons, presses, drags and releases.
      if (purpose !== "Hover" || el.matches(control)) return box;
      let x0 = Math.max(left, box.left),
        x1 = Math.min(left + width, box.left + box.width),
        y0 = Math.max(top, box.top),
        y1 = Math.min(top + height, box.top + box.height);
      let depth = 0;
      for (let e = el.parentElement; e && e !== root; e = e.parentElement) {
        if (++depth > 32) return box;
        const wide = e.scrollWidth > e.clientWidth;
        const tall = e.scrollHeight > e.clientHeight;
        if (!wide && !tall) continue;
        const style = view.getComputedStyle(e);
        const outer = e.getBoundingClientRect();
        if (wide && style.overflowX !== "visible") {
          x0 = Math.max(x0, outer.left);
          x1 = Math.min(x1, outer.left + outer.width);
        }
        if (tall && style.overflowY !== "visible") {
          y0 = Math.max(y0, outer.top);
          y1 = Math.min(y1, outer.top + outer.height);
        }
      }
      return { left: x0, top: y0, width: x1 - x0, height: y1 - y0 };
    }
    function unsafe(el) {
      if (!el || el.closest(blocked) || el.isContentEditable) return true;
      for (let e = el; e; e = e.parentElement) {
        if (e.shadowRoot || e.localName.includes("-")) return true;
        // A label can activate a different target (including a file input).
        // A direct hit on its own slider doesn't delegate through the label.
        if (
          e.localName === "label" &&
          !(el.localName === "input" && el.type === "range" && e.control === el)
        )
          return true;
        if (
          e.localName === "input" &&
          !["range", "checkbox", "radio", "button"].includes(e.type)
        )
          return true;
        if (
          e.localName === "button" &&
          (e.form || e.hasAttribute("form")) &&
          e.type !== "button"
        )
          return true;
        if (e.localName === "a" || e.localName === "area") {
          if (
            e.hasAttribute("download") ||
            (e.target && e.target !== "_self") ||
            (e.hasAttribute("href") && !/^https?:/.test(e.href))
          )
            return true;
        }
      }
      return false;
    }

    // Prefer a stable test id or element id. For plain markup keep the
    // sibling path to the nearest named ancestor. A button or link also
    // has to agree on its purpose, even when a framework reuses an id.
    function identity(el, isControl) {
      if (el === root && scrolling && !isControl)
        return fingerprint("viewport");
      let parts = [];
      if (isControl || (!scrolling && el.matches(control))) {
        parts.push(
          el.getAttribute("role"),
          el.getAttribute("aria-label"),
          el.getAttribute("type"),
          el.hasAttribute("disabled"),
        );
        // A matched toggle can still perform opposite actions. Compare
        // live state before a press or keyboard action, never on release
        // after a page may already have reacted to pointer down. Leave
        // slider values and other form contents in the individual panes.
        if (keyboard || (purpose === "Press" && !isControl)) {
          if (el.matches(":disabled")) parts.push(":disabled");
          for (const name of [
            "aria-expanded",
            "aria-pressed",
            "aria-checked",
            "aria-selected",
          ]) {
            if (el.hasAttribute(name)) parts.push(name, el.getAttribute(name));
          }
          if (
            el.localName === "input" &&
            ["checkbox", "radio"].includes(el.type)
          )
            parts.push(el.checked, el.indeterminate);
          if (
            el.localName === "summary" &&
            el.parentElement?.localName === "details"
          )
            parts.push(el.parentElement.open);
        }
        if (el.localName === "a" || el.localName === "area")
          parts.push(String(el.href));
        if (
          ["button", "a", "summary"].includes(el.localName) &&
          !el.querySelector("input,textarea,select,[contenteditable]")
        ) {
          parts.push(el.textContent.slice(0, 256).trim().replace(/\s+/g, " "));
        }
      }
      for (let e = el; e; e = e.parentElement) {
        parts.push(e.localName);
        if (e.id && doc.getElementById(e.id) === e) {
          parts.push("#", e.id);
          break;
        }
        let index = 0;
        for (
          let p = e.previousElementSibling;
          p;
          p = p.previousElementSibling
        ) {
          if (++index > 2048) throw new RangeError();
        }
        parts.push(e.getAttribute("data-testid"), index);
        if (parts.length > 150) throw new RangeError();
      }
      return fingerprint(JSON.stringify(parts));
    }
    const active = doc.activeElement || doc.body;
    if (!active || (keyboard && unsafe(active))) return fail("Sensitive");
    const focus =
      active === doc.body || active === doc.documentElement
        ? [0, 0]
        : identity(active, true);
    if (expected && !equal(expected.focus, focus)) return fail("Focus");

    const extent = (el) =>
      Math.max(
        0,
        horizontal
          ? el.scrollWidth - el.clientWidth
          : el.scrollHeight - el.clientHeight,
      );
    function region(el) {
      if (scrolling) {
        for (let e = el; e && e !== root; e = e.parentElement) {
          if (extent(e) > 0) {
            const style = view.getComputedStyle(e);
            const overflow = horizontal ? style.overflowX : style.overflowY;
            if (/^(auto|scroll|overlay)$/.test(overflow)) return e;
          }
        }
        return root;
      }
      return el.closest(control) || el;
    }
    function hit(x, y) {
      if (x < left || x >= left + width || y < top || y >= top + height)
        return null;
      const leaf = doc.elementFromPoint(x, y);
      if (!leaf) return null;
      return { leaf, element: region(leaf) };
    }
    function allowed(leaf) {
      if (scrolling || purpose === "Hover")
        return !leaf.closest("iframe,frame,object,embed,portal");
      return !unsafe(leaf);
    }
    let x = xs(at.x),
      y = ys(at.y);
    let sample = keyboard ? { leaf: active, element: active } : hit(x, y);
    if (!sample) return fail("Layout");
    if (!allowed(sample.leaf)) return fail("Sensitive");
    let element = sample.element;
    let node = identity(element, keyboard);
    let box = bounds(element);
    if (expected && !keyboard) {
      if (!equal(node, expected.node)) {
        // Only search a bounded set of identifiable controls. Arbitrary
        // text, a hidden element or a matching label alone never wins.
        const alternatives = doc.querySelectorAll(
          "[id],[data-testid]," + control,
        );
        let found = null;
        if (scrolling && equal(identity(root, false), expected.node))
          found = root;
        else {
          for (let i = 0; i < Math.min(alternatives.length, 512); i++) {
            const other = alternatives[i];
            if (equal(identity(other, false), expected.node)) {
              if (found) return fail("Control");
              found = other;
            }
          }
        }
        if (!found) return fail("Control");
        element = found;
        node = identity(element, false);
        box = bounds(element);
      }
      x = box.left + box.width * (expected.within.x / 65535);
      y = box.top + box.height * (expected.within.y / 65535);
      const mapped = hit(x, y);
      if (!mapped || mapped.element !== element) return fail("Layout");
      if (!allowed(mapped.leaf)) return fail("Sensitive");
    }
    if (expected && !equal(node, expected.node)) return fail("Control");
    if (!keyboard && !(box.width > 0 && box.height > 0)) return fail("Layout");

    let offset = 0;
    if (scrolling) {
      const length = extent(element);
      const pos = horizontal ? "scrollLeft" : "scrollTop";
      if (align && expected) {
        if (!length && expected.offset !== 0) return fail("Layout");
        const goal = (expected.offset / 32767) * length;
        if (Math.abs(element[pos] - goal) > 1) {
          element.scrollTo({
            [horizontal ? "left" : "top"]: goal,
            behavior: "instant",
          });
        }
      }
      // scrollHeight and clientHeight are rounded independently. WebKit at
      // 125% scale can stop at 124 in a nominal 125px range. Sending that
      // fraction would leave a 40,000px peer 320px short of the end. Limit
      // the tolerance on tiny ranges and keep the sign for RTL and reverse.
      if (length) {
        const actual = element[pos];
        const atEnd = length - Math.abs(actual) <= Math.min(1, length / 100);
        offset = Math.round(32767 * (atEnd ? Math.sign(actual) : actual / length));
      }
    }
    const within = keyboard
      ? { x: 0, y: 0 }
      : {
          x: fraction((x - box.left) / box.width),
          y: fraction((y - box.top) / box.height),
        };
    const position =
      expected && !keyboard
        ? { x: fraction((x - left) / paneWidth), y: fraction((y - top) / paneHeight) }
        : at;
    return {
      id,
      result: {
        Ok: { at: position, target: { page, node, focus, within, offset } },
      },
    };
  } catch {
    return fail("Layout");
  }
}
