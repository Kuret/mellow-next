// Also embedded in the CEF renderer and the Gecko content actor. Keep the
// input numeric and the result free of page text, URLs and DOM references.
function mellowTarget(doc, query, guidePort) {
  const { id, purpose, at } = query;
  const measuring = purpose === "MeasureX" || purpose === "MeasureY";
  const expected = measuring ? null : query.expected;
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

    const inserting = purpose === "InsertSample";
    const sampling = inserting || purpose === "SampleField";
    if (inserting && !expected) return fail("Interrupted");
    if (sampling && guidePort !== undefined) return fail("Sensitive");
    const keyboard = purpose === "Keyboard";
    const align = measuring || purpose === "AlignX" || purpose === "AlignY";
    const original = align ? query.expected?.node : null;
    const pan = purpose === "PanX" || purpose === "PanY";
    const scrolling = pan || align || purpose === "ScrollX" || purpose === "ScrollY";
    const horizontal =
      purpose === "PanX" || purpose === "ScrollX" ||
      purpose === "AlignX" || purpose === "MeasureX";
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
    const dialogs = "dialog,[role=dialog]";
    const restricted =
      "iframe,frame,embed,object,portal,textarea,select,option,[popover],video,audio,[contenteditable]:not([contenteditable=false]),[role=textbox],[role=combobox],[role=searchbox],[role=spinbutton],[role=alertdialog],[aria-disabled=true],[inert]";
    const blocked = restricted + "," + dialogs;
    const control =
      "a,area,input,button,summary,[role],[tabindex],[draggable=true]";
    // A consent layer can live in an open shadow tree on an empty, randomly
    // named host. Identify the visible dialog inside it. Never follow a
    // frame, a slot, an opaque component or a second shadow boundary.
    const treeOf = (el) => el.getRootNode?.() ?? doc;
    const layers = new Map();
    function privacyLayer(dialog) {
      if (!dialog) return null;
      if (layers.has(dialog)) return layers.get(dialog);
      layers.set(dialog, null);
      const tree = treeOf(dialog);
      const host = tree.host;
      if (
        tree !== doc &&
        (!host ||
          host.shadowRoot !== tree ||
          treeOf(host) !== doc ||
          host.localName !== "div" ||
          host.closest(
            blocked + ",form,label,a,button,[hidden],[aria-hidden=true]",
          ))
      )
        return null;
      if (
        !(dialog.localName === "dialog" && dialog.hasAttribute("open")) &&
        dialog.getAttribute("aria-modal") !== "true"
      )
        return null;
      if (
        dialog.parentElement?.closest(dialogs) ||
        dialog.closest(restricted + ",form,[hidden],[aria-hidden=true]") ||
        dialog.querySelector(
          "form,iframe,frame,object,embed,slot,textarea,select,[contenteditable],input:not([type=checkbox]):not([type=radio]),[role=textbox]",
        )
      )
        return null;
      const ref = dialog.getAttribute("aria-labelledby");
      const title = ref
        ? tree.getElementById(ref)
        : dialog.querySelector("h1,h2,[role=heading]");
      if (ref && (!title || !dialog.contains(title))) return null;
      const name = (
        dialog.getAttribute("aria-label") ||
        title?.textContent ||
        ""
      )
        .trim()
        .replace(/\s+/g, " ");
      if (
        !name ||
        name.length > 256 ||
        !/cookie|privacy|consent|datenschutz/i.test(name)
      )
        return null;
      // Saving can apply different choices even with an identical button.
      // Compare toggle states on press without reading any field values.
      const state = [];
      if (purpose === "Press") {
        const choices = dialog.querySelectorAll(
          "input,[aria-checked],[aria-pressed]",
        );
        if (choices.length > 128) return null;
        for (const choice of choices) {
          state.push([
            choice.id,
            choice.getAttribute("name"),
            choice.checked,
            choice.indeterminate,
            choice.getAttribute("aria-checked"),
            choice.getAttribute("aria-pressed"),
          ]);
        }
      }
      const layer = {
        identity: fingerprint(
          JSON.stringify([dialog.localName, dialog.id, name, tree !== doc]),
        ),
        choices: fingerprint(JSON.stringify(state)),
      };
      layers.set(dialog, layer);
      return layer;
    }

    function privacyButton(leaf, dialog, locating) {
      const button = leaf.closest("button");
      if (
        !button ||
        button.form ||
        button.hasAttribute("form") ||
        (button.hasAttribute("type") && button.type !== "button") ||
        button.matches(":disabled") ||
        button.hasAttribute("formaction") ||
        button.hasAttribute("popovertarget") ||
        button.hasAttribute("commandfor") ||
        button.querySelector(
          "a,input,button,select,textarea,[contenteditable]",
        ) ||
        !button.textContent.trim() ||
        button.textContent.length > 256 ||
        leaf.closest("[hidden],[aria-hidden=true]") ||
        leaf.closest(control) !== button
      )
        return false;
      if (locating) return true;
      const key = button.id || button.getAttribute("data-testid");
      if (!key) return false;
      const buttons = dialog.querySelectorAll("button");
      if (buttons.length > 512) return false;
      let matches = 0;
      for (const other of buttons)
        if ((other.id || other.getAttribute("data-testid")) === key) matches++;
      return matches === 1;
    }
    function bounds(el) {
      if (el === root && scrolling) return { left, top, width, height };
      const box = el.getBoundingClientRect();
      // Different list lengths put the same fraction of a tall background
      // outside a peer's scroller. Map hovers and pans to the visible part.
      // Keep the full target for buttons, presses, drags and releases.
      if (!pan && (purpose !== "Hover" || el.matches(control))) return box;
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
    function unsafe(el, locating = false) {
      if (!el || el.closest(restricted) || el.isContentEditable) return true;
      const dialog = el.closest(dialogs);
      if (dialog) {
        if (keyboard || !privacyLayer(dialog)) return true;
        // A follower may start on bare dialog text. Only the final,
        // re-hit-tested point can authorize a click on a named button.
        const plain = el.closest(control) === dialog;
        if (!((locating || pan) && plain) && !privacyButton(el, dialog, locating))
          return true;
      }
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

    // Sample text is one public constant, never user input or a clipboard
    // value. Leave forms, masked controls and existing edits alone. No
    // field value is fingerprinted or returned to the calling process.
    const example = "Café 42";
    function emptyField(el) {
      if (
        !(
          el.localName === "textarea" ||
          (el.localName === "input" && ["text", "search"].includes(el.type))
        ) ||
        !el.isConnected ||
        el.disabled ||
        el.readOnly ||
        el.form ||
        el.hasAttribute("form") ||
        el.hasAttribute("list") ||
        el.matches(":disabled") ||
        el.isContentEditable ||
        el.closest(
          "form,dialog,[popover],[inert],[hidden],[aria-hidden=true],[aria-disabled=true],[aria-readonly=true],[contenteditable],a,button,[role=button],[role=dialog],[role=alertdialog]",
        ) ||
        !/^(?:off)?$/i.test(el.getAttribute("autocomplete") || "") ||
        !/^(?:text|search)?$/i.test(el.getAttribute("inputmode") || "") ||
        (el.maxLength >= 0 && el.maxLength < example.length) ||
        typeof el.setRangeText !== "function"
      )
        return false;
      const sensitive =
        /pass(word|code|phrase|wd)|secret|username|login|credit|card|token|ccnum|cv[cv]|csc|securitycode|onetime|otp|^pin(code|number)?$|verificationcode/i;
      if (
        [
          el.id,
          el.getAttribute("name"),
          el.getAttribute("aria-label"),
          el.getAttribute("placeholder"),
        ].some((v) => v && sensitive.test(v.replace(/[-_\s]+/g, "")))
      )
        return false;
      for (let e = el; e; e = e.parentElement) {
        if (e.shadowRoot || e.localName.includes("-")) return false;
        const style = view.getComputedStyle(e);
        if (
          style.opacity === "0" ||
          style.visibility === "hidden" ||
          (style.webkitTextSecurity && style.webkitTextSecurity !== "none")
        )
          return false;
      }
      return el.value === "";
    }

    // Prefer a stable test id or element id. For plain markup keep the
    // sibling path to the nearest named ancestor. A button or link also
    // has to agree on its purpose, even when a framework reuses an id.
    function identity(el, isControl) {
      if (el === root && scrolling && !isControl)
        return fingerprint("viewport");
      const modal = privacyLayer(el.closest(dialogs));
      const parts = modal ? ["privacy", ...modal.identity] : [];
      if (modal && !isControl && purpose === "Press") parts.push(...modal.choices);
      if (sampling && !isControl) {
        parts.push(
          el.type,
          el.getAttribute("name"),
          el.getAttribute("placeholder"),
        );
      }
      if (isControl || sampling || (!scrolling && el.matches(control))) {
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
        if (e.id && treeOf(e).getElementById(e.id) === e) {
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
    let active = doc.activeElement || doc.body;
    const innerFocus = active?.shadowRoot?.activeElement;
    if (innerFocus && privacyLayer(innerFocus.closest(dialogs))) active = innerFocus;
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
    const pos = horizontal ? "scrollLeft" : "scrollTop";
    function positionOf(el) {
      const length = extent(el);
      if (!length) return 0;
      // WebKit can stop at 124 in a nominal 125px range at 125% zoom.
      // Keep short ranges, right-to-left and reverse flows intact.
      const actual = el[pos];
      const atEnd = length - Math.abs(actual) <= Math.min(1, length / 100);
      return Math.round(32767 * (atEnd ? Math.sign(actual) : actual / length));
    }
    function region(el, original) {
      if (sampling) return el;
      if (scrolling) {
        // After a wheel event, a list may have slid under the pointer.
        // Look up through the hit's ancestors only. Wheel delivery and
        // anchor selection must still use the nearest scrolling element.
        if (original && equal(identity(root, false), original)) return root;
        let nearest;
        for (let e = el; e && e !== root; e = e.parentElement) {
          if (extent(e) > 0) {
            const style = view.getComputedStyle(e);
            const overflow = horizontal ? style.overflowX : style.overflowY;
            if (!/^(auto|scroll|overlay)$/.test(overflow)) continue;
            if (!original || equal(identity(e, false), original)) return e;
            nearest ??= e;
          }
        }
        return nearest || root;
      }
      return el.closest(control) || el;
    }
    function hit(x, y, original) {
      if (x < left || x >= left + width || y < top || y >= top + height)
        return null;
      let leaf = doc.elementFromPoint(x, y);
      if (!leaf) return null;
      if (!sampling && leaf.shadowRoot) {
        const inner = leaf.shadowRoot.elementFromPoint?.(x, y);
        if (inner && treeOf(inner) === leaf.shadowRoot && privacyLayer(inner.closest(dialogs)))
          leaf = inner;
      }
      return { leaf, element: region(leaf, original) };
    }
    function allowed(leaf, locating = false) {
      if (sampling) return emptyField(leaf);
      if (pan) return !unsafe(leaf);
      if (scrolling || purpose === "Hover")
        return !leaf.closest("iframe,frame,object,embed,portal");
      return !unsafe(leaf, locating);
    }
    // Only a finger that already crossed Android's drag threshold can
    // request a pan. Controls and custom gestures need exact drag hits.
    function canPan({ leaf, element }) {
      const target = leaf.closest(control);
      if ((target && !(target.matches(dialogs) && privacyLayer(target))) ||
          leaf.closest("canvas,form,[onclick],[onpointerdown],[ontouchstart]"))
        return false;
      const axis = horizontal ? "pan-x" : "pan-y";
      for (let e = leaf; e; e = e.parentElement) {
        const style = view.getComputedStyle(e);
        const touch = style.touchAction || "auto";
        if (touch !== "auto" && touch !== "manipulation" && !touch.split(" ").includes(axis))
          return false;
        if (e === element) {
          const overflow = horizontal ? style.overflowX : style.overflowY;
          return overflow !== "hidden" && overflow !== "clip";
        }
      }
      return false;
    }
    // Different line wrapping puts unnamed text a row or two away from
    // the same screen point. For a hover alone, compare what surrounds
    // the point and a margin above or below it: a few ancestors, their
    // closest siblings and the first descendants of each. Only the exact
    // expected identity counts, and its mapped point is hit-tested again.
    function nearby(from) {
      const seen = new Set([element]);
      let found = null,
        budget = 384;
      const check = (el) => {
        if (found === false || seen.has(el) || --budget < 0) return;
        seen.add(el);
        try {
          if (equal(identity(el, false), expected.node))
            found = found ? false : el;
        } catch {}
      };
      const inside = (el) => {
        check(el);
        if (typeof doc.createTreeWalker !== "function") return;
        const walker = doc.createTreeWalker(el, 1);
        for (let i = 0, e; i < 12 && (e = walker.nextNode()); i++) check(e);
      };
      for (const dy of [0, -16, 16, -32, 32]) {
        let e = dy ? hit(x, y + dy)?.leaf : from;
        for (let depth = 0; e && e !== root && depth < 4; depth++) {
          check(e);
          let before = e.previousElementSibling,
            after = e.nextElementSibling;
          for (let i = 0; i < 8 && (before || after); i++) {
            if (before) inside(before);
            if (after) inside(after);
            before = before?.previousElementSibling;
            after = after?.nextElementSibling;
          }
          e = e.parentElement;
        }
      }
      return found;
    }
    // The bounding box of a link that wraps onto a second line mostly
    // covers other text. From a point in that empty part, walk the same
    // fraction along its line boxes. A point on a line box that hit
    // something else is covered and stays that way.
    function along(el, within, px, py) {
      if (typeof el.getClientRects !== "function") return null;
      const all = el.getClientRects();
      if (!(all.length > 1 && all.length <= 16)) return null;
      const lines = [];
      let total = 0;
      for (let i = 0; i < all.length; i++) {
        const line = all[i];
        if (!(line.width > 0 && line.height > 0)) continue;
        if (
          px >= line.left &&
          px < line.left + line.width &&
          py >= line.top &&
          py < line.top + line.height
        )
          return null;
        lines.push(line);
        total += line.width;
      }
      const inset = (v, size) => Math.max(0, Math.min(v, size - 0.5));
      let rest = (within.x / 65535) * total;
      for (let i = 0; i < lines.length; i++) {
        const line = lines[i];
        if (rest < line.width || i === lines.length - 1)
          return {
            x: line.left + inset(rest, line.width),
            y: line.top + inset((within.y / 65535) * line.height, line.height),
          };
        rest -= line.width;
      }
      return null;
    }
    let x = xs(at.x),
      y = ys(at.y);
    let sample = keyboard ? { leaf: active, element: active } : hit(x, y, original);
    if (!sample) return fail("Layout");
    // A follower's matching field can be elsewhere. Only the read-only
    // check may locate it. Application needs the exact point just checked.
    const locate = sampling && expected && !inserting;
    if (!locate && !allowed(sample.leaf, !!expected && !keyboard)) return fail("Sensitive");
    if (pan && (!canPan(sample) || (!expected && !extent(sample.element))))
      return fail("Control");
    let element = sample.element;
    let node = identity(element, keyboard);
    // At a list edge, a native wheel may move the containing page or
    // panel. Follow that parent only if its position actually changed
    // and the list stayed at the edge or slid away from the pointer.
    const parent = measuring && query.expected?.outer;
    if (parent && (!equal(node, original) || positionOf(element) === query.expected.offset)) {
      const scroller = region(sample.leaf, parent.node);
      if (equal(identity(scroller, false), parent.node) &&
          positionOf(scroller) !== parent.offset) {
        element = scroller;
        node = parent.node;
      }
    }
    let box = bounds(element);
    if (expected && !keyboard && !inserting) {
      if (!equal(node, expected.node)) {
        // Only search a bounded set of identifiable controls. Arbitrary
        // text, a hidden element or a matching label alone never wins.
        const alternatives = treeOf(sample.leaf).querySelectorAll(
          sampling ? "input,textarea" : "[id],[data-testid]," + control,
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
        if (!found && purpose === "Hover") found = nearby(sample.leaf);
        if (!found) return fail("Control");
        element = found;
        node = identity(element, false);
        box = bounds(element);
      }
      x = box.left + box.width * (expected.within.x / 65535);
      y = box.top + box.height * (expected.within.y / 65535);
      let mapped = hit(x, y, original);
      if (purpose === "Hover" && mapped && mapped.element !== element) {
        const part = along(element, expected.within, x, y);
        if (part) {
          x = part.x;
          y = part.y;
          mapped = hit(x, y);
        }
      }
      if (!mapped || mapped.element !== element) return fail("Layout");
      if (!allowed(mapped.leaf)) return fail("Sensitive");
      if (pan && (!canPan(mapped) || !extent(mapped.element))) return fail("Control");
    }
    if (expected && !equal(node, expected.node)) return fail("Control");
    if (!keyboard && !(box.width > 0 && box.height > 0)) return fail("Layout");

    if (inserting) {
      // Revalidate after the page handles beforeinput. It can veto,
      // populate, cover or replace the field synchronously. Do not send a
      // click, move focus, submit a form or run an arbitrary keyboard event.
      const event = (type) =>
        new view.InputEvent(type, {
          inputType: "insertText",
          data: example,
          bubbles: true,
          composed: true,
          cancelable: type === "beforeinput",
        });
      const input = event("input");
      if (!element.dispatchEvent(event("beforeinput"))) return fail("Control");
      if (!equal(fingerprint(doc.URL), page)) return fail("Page");
      if (doc.activeElement !== active) return fail("Focus");
      if (hit(x, y)?.leaf !== element) return fail("Layout");
      if (!emptyField(element)) return fail("Sensitive");
      if (!equal(identity(element, false), node)) return fail("Control");
      element.setRangeText(example, 0, 0, "end");
      element.dispatchEvent(input);
      if (element.value !== example) return fail("Control");
    }
    // On a settled scroll, keep the same part of a named item in view.
    // Send only a checksum and two fractions. Never use a peer's name as
    // a selector, a click target or the identity of the scroll container.
    function anchorKey(el) {
      const test = el.getAttribute("data-testid");
      const name = test || el.id;
      if (!name || name.length > 128) return null;
      return fingerprint(JSON.stringify([el.localName, !!test, name]));
    }
    function uniqueItem(key) {
      // Only scan small trees, even if a page has a million descendants.
      if (typeof doc.createTreeWalker !== "function") return null;
      const walker = doc.createTreeWalker(element, 1);
      let result = null;
      for (let i = 0; i <= 1024; i++) {
        const el = walker.nextNode();
        if (!el) return result;
        const candidate = anchorKey(el);
        if (candidate && equal(candidate, key)) {
          if (result) return null;
          result = el;
        }
      }
      return null;
    }
    const start = horizontal ? "left" : "top";
    const size = horizontal ? "width" : "height";
    function anchorRect(el) {
      if (
        !el ||
        el === element ||
        el.closest(blocked + ",form,input,button") ||
        region(el) !== element
      )
        return null;
      // Only simple flow geometry gives a one-to-one mapping between
      // scroll pixels and the distance an item moves in the viewport.
      let depth = 0;
      let inRegion = true;
      for (let e = el; e; e = e.parentElement) {
        if (e === element) inRegion = false;
        if (++depth > 32 || e.shadowRoot || e.localName.includes("-"))
          return null;
        const style = view.getComputedStyle(e);
        if (
          /^(fixed|sticky)$/.test(style.position) ||
          (inRegion && style.position === "absolute") ||
          style.visibility === "hidden" ||
          style.opacity === "0" ||
          (style.transform && style.transform !== "none") ||
          (style.scale && style.scale !== "none") ||
          (style.zoom && !["normal", "1"].includes(style.zoom))
        )
          return null;
      }
      const rect = el.getBoundingClientRect();
      return rect.width > 0 && rect.height > 0 && rect[size] <= box[size] * 1.5
        ? rect
        : null;
    }
    function visibleItem(line) {
      const center = box[start] + box[size] * line;
      const middle = horizontal ? hit(center, y) : hit(x, center);
      if (middle?.element !== element || !allowed(middle.leaf)) return;
      let depth = 0;
      for (let e = middle.leaf; e && e !== element; e = e.parentElement) {
        if (++depth > 32) return;
        const key = anchorKey(e);
        if (!key) continue;
        const rect = anchorRect(e);
        if (!rect || center < rect[start] || center >= rect[start] + rect[size])
          continue;
        if (uniqueItem(key) !== e) return;
        return {
          key,
          item: fraction((center - rect[start]) / rect[size]),
          viewport: fraction(line),
        };
      }
    }
    let anchor, outer;
    let offset = 0;
    if (scrolling) {
      const length = extent(element);
      if (align && expected) {
        if (!length && expected.offset !== 0) return fail("Layout");
        let goal = (expected.offset / 32767) * length;
        if (
          expected.anchor &&
          expected.offset &&
          Math.abs(expected.offset) < 32767
        ) {
          const hint = expected.anchor;
          const rect = anchorRect(uniqueItem(hint.key));
          if (rect) {
            const item = rect[start] + (hint.item / 65535) * rect[size];
            const line = box[start] + (hint.viewport / 65535) * box[size];
            const sign = Math.sign(expected.offset);
            const adjusted = sign * (element[pos] + item - line);
            goal = sign * Math.max(0, Math.min(length, adjusted));
          }
        }
        if (Math.abs(element[pos] - goal) > 1) {
          element.scrollTo({
            [horizontal ? "left" : "top"]: goal,
            behavior: "instant",
          });
        }
      }
      offset = positionOf(element);
      const edge = !offset || Math.abs(offset) === 32767;
      if (align && !expected && !edge)
        anchor = visibleItem(0.5) || visibleItem(0.25);
      if (!align && edge && element !== root) {
        const style = view.getComputedStyle(element);
        const behavior = horizontal
          ? style.overscrollBehaviorX
          : style.overscrollBehaviorY;
        if (behavior !== "contain" && behavior !== "none") {
          const scroller = region(element.parentElement);
          if (extent(scroller) > 0) {
            outer = { node: identity(scroller, false), offset: positionOf(scroller) };
          }
        }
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
        Ok: { at: position, target: { page, node, focus, within, offset, anchor, outer } },
      },
    };
  } catch {
    return fail("Layout");
  }
}
