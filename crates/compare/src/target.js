// Also embedded in the CEF renderer and the Gecko content actor. Keep the
// input numeric and the result free of page text, URLs and DOM references.
// The same routine runs in the top document and in every frame below it.
function mellowTarget(doc, query, guidePort, host) {
  const { id, purpose, at } = query;
  const expected = query.expected ?? null;
  const fail = (Err) => ({ id, result: { Err } });
  try {
    const view = doc.defaultView;
    const top = view && view.parent === view;
    if (
      !view ||
      // Only the native Ladybird test helper supplies this third argument.
      // Its entire document is compiled into the binary.
      (guidePort === undefined
        ? top && !/^https?:/.test(doc.URL)
        : doc.URL !== "about:srcdoc" ||
          !Number.isInteger(guidePort) ||
          guidePort < 1 ||
          guidePort === 80 ||
          guidePort > 65535)
    )
      return fail("Page");

    // A frame is named by its position in its parent's list of windows. A
    // parent and its child agree on that number without a message, even
    // across origins. Frames inside a shadow tree are not in that list. Tell
    // those apart by size. Each question reaches one frame. Others stay out.
    const UNLISTED = 65535;
    const listed = (parent, child) => {
      const count = Math.min(parent.length, 1024);
      for (let i = 0; i < count; i++) if (parent[i] === child) return i;
      return UNLISTED;
    };
    const wanted = query.frame ?? [];
    if (guidePort === undefined) {
      const own = [];
      for (let w = view; w.parent !== w && own.length < 8; w = w.parent)
        own.unshift(listed(w.parent, w));
      const last = wanted.length - 1;
      if (
        own.length !== wanted.length ||
        own.some((n, i) => n !== wanted[i].index) ||
        (last >= 0 &&
          own[last] === UNLISTED &&
          (Math.abs(view.innerWidth - wanted[last].width) > 1 ||
            Math.abs(view.innerHeight - wanted[last].height) > 1))
      )
        return null;
    }
    if (!doc.documentElement) return fail("Page");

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
    const NONE = [0, 0];
    const equal = (a, b) => a[0] === b[0] && a[1] === b[1];
    const blank = (a) => !a[0] && !a[1];
    const hint = (value) => (value ? fingerprint(String(value)) : NONE);
    // Typing and clicks never cross an origin, in a page or in a frame.
    const origin = fingerprint(
      guidePort === undefined
        ? String(view.origin ?? view.location.origin)
        : "http://127.0.0.1:" + guidePort,
    );
    const measuring = purpose === "MeasureX" || purpose === "MeasureY";
    if (expected && !measuring && !equal(origin, expected.origin))
      return fail("Page");

    const inserting = purpose === "InsertSample";
    const sampling = inserting || purpose === "SampleField";
    if (inserting && !expected) return fail("Interrupted");
    if (sampling && guidePort !== undefined) return fail("Sensitive");
    const keyboard = purpose === "Keyboard";
    const choosing = purpose === "Choice" || purpose === "Choose";
    const align = measuring || purpose === "AlignX" || purpose === "AlignY";
    const pan = purpose === "PanX" || purpose === "PanY";
    const scrolling =
      pan || align || purpose === "ScrollX" || purpose === "ScrollY";
    const horizontal = /X$/.test(purpose);

    const root = doc.scrollingElement || doc.documentElement;
    const viewport = view.visualViewport;
    const width = viewport?.width || view.innerWidth;
    const height = viewport?.height || view.innerHeight;
    const left = viewport?.offsetLeft || 0,
      above = viewport?.offsetTop || 0;
    if (!(width > 0 && height > 0)) return fail("Layout");
    const fraction = (v) => Math.round(Math.max(0, Math.min(1, v)) * 65535);
    // Input covers the whole pane, including any classic scrollbars. The
    // visual viewport excludes those gutters. Keep fractional CSS extents
    // and a pinched viewport intact, and never map a gutter onto a control.
    const unpinched = viewport?.scale === 1 && !left && !above;
    const span = (visible, full) =>
      unpinched && full > visible + 1 ? full : visible;
    const paneWidth = span(width, view.innerWidth);
    const paneHeight = span(height, view.innerHeight);
    const point = (p) => ({
      x: left + Math.min(paneWidth - 0.5, (p.x / 65535) * paneWidth),
      y: above + Math.min(paneHeight - 0.5, (p.y / 65535) * paneHeight),
    });
    const inside = (p) =>
      p.x >= left && p.x < left + width && p.y >= above && p.y < above + height;
    const fractions = (p) => ({
      x: fraction((p.x - left) / paneWidth),
      y: fraction((p.y - above) / paneHeight),
    });
    // A box may reach outside the viewport. Keep its real position so that a
    // drag can follow the same part of a control that is partly covered.
    const extentOf = (box) => {
      const unit = (v, full) =>
        Math.max(-8388608, Math.min(8388607, Math.round((v / full) * 65535)));
      return [
        unit(box.left - left, paneWidth),
        unit(box.top - above, paneHeight),
        unit(box.width, paneWidth),
        unit(box.height, paneHeight),
      ];
    };

    // Follow the tree as it is drawn, through open shadow roots and slots.
    const up = (el) =>
      el.assignedSlot || el.parentElement || el.getRootNode?.()?.host || null;
    function closest(el, selector) {
      for (let e = el; e; e = up(e)) if (e.matches(selector)) return e;
      return null;
    }
    function holds(outer, el) {
      for (let e = el; e; e = up(e)) if (e === outer) return true;
      return false;
    }
    function leafAt(p) {
      if (!inside(p)) return null;
      let leaf = doc.elementFromPoint(p.x, p.y);
      for (let depth = 0; leaf?.shadowRoot && depth < 16; depth++) {
        const inner = leaf.shadowRoot.elementFromPoint?.(p.x, p.y);
        if (!inner || inner === leaf) break;
        leaf = inner;
      }
      return leaf;
    }
    // Every element that passes a cheap test, in the order of the page.
    function everything(wanted) {
      const found = [];
      const trees = [doc];
      let budget = 60000;
      for (let i = 0; i < trees.length && i < 256; i++) {
        for (const el of trees[i].querySelectorAll("*")) {
          if (--budget < 0 || found.length >= 8192) return found;
          if (wanted(el)) found.push(el);
          if (el.shadowRoot) trees.push(el.shadowRoot);
        }
      }
      return found;
    }

    const FRAMES = "iframe,frame";
    const FIELDS =
      "input,textarea,select,[contenteditable]:not([contenteditable=false]),[role=textbox],[role=combobox],[role=searchbox],[role=spinbutton]";
    const SOLID =
      "a[href],area[href],button,summary,label,option,video,audio,[role=button],[role=link],[role=checkbox],[role=radio],[role=switch],[role=tab],[role=menuitem],[role=option],[role=slider]," +
      FIELDS;
    const LOOSE = "[onclick],[tabindex],[draggable=true]";

    // The thing a person aims at, not the text node or icon they happen to
    // hit inside it. Plain elements often act as buttons too. A pointer
    // cursor tells those apart from text.
    function control(leaf) {
      const solid = closest(leaf, SOLID);
      if (solid) return solid;
      const loose = closest(leaf, LOOSE);
      if (loose && !loose.querySelector(SOLID)) return loose;
      let el = leaf;
      if (view.getComputedStyle(el).cursor === "pointer") {
        for (
          let next = up(el);
          next && view.getComputedStyle(next).cursor === "pointer";
          next = up(el)
        )
          el = next;
      }
      return el;
    }
    const editable = (el) =>
      el.isContentEditable ||
      (el.matches(FIELDS) &&
        !(
          el.localName === "input" &&
          /^(?:button|submit|reset|image|checkbox|radio|range|color|file)$/.test(
            el.type,
          )
        ) &&
        el.localName !== "select");

    const tidy = (text) =>
      text
        .slice(0, 400)
        .trim()
        .replace(/\s+/g, " ")
        .toLowerCase()
        .replace(/\d+/g, "#")
        .slice(0, 200);
    // What a control says it does. Never read a value the user could have
    // typed. Counters differ between two loads, so digits don't count.
    function labelOf(el) {
      const said = el.getAttribute("aria-label");
      if (said?.trim()) return tidy(said);
      const ref = el.getAttribute("aria-labelledby");
      const title =
        ref && el.getRootNode?.()?.getElementById?.(ref.split(/\s/)[0]);
      if (title?.textContent?.trim()) return tidy(title.textContent);
      if (el.localName === "input" && /^(?:button|submit|reset)$/.test(el.type))
        return tidy(String(el.value || el.type));
      if (editable(el) || el.localName === "select" || el.localName === "input")
        return tidy(
          el.getAttribute("placeholder") ||
            el.labels?.[0]?.textContent ||
            el.getAttribute("title") ||
            "",
        );
      const text = el.textContent?.trim();
      // A whole article isn't a name.
      if (text) return text.length <= 1200 ? tidy(text) : "";
      return tidy(
        el.getAttribute("title") ||
          el.getAttribute("alt") ||
          el.querySelector("[alt]")?.getAttribute("alt") ||
          el.querySelector("[aria-label]")?.getAttribute("aria-label") ||
          el.querySelector("title")?.textContent ||
          "",
      );
    }
    const testOf = (el) =>
      el.getAttribute("data-testid") ||
      el.getAttribute("data-test") ||
      el.getAttribute("data-test-id") ||
      el.getAttribute("data-qa") ||
      el.getAttribute("data-cy");
    function destination(el) {
      if (!/^(?:a|area)$/.test(el.localName) || !el.hasAttribute("href"))
        return "";
      const raw = el.getAttribute("href");
      if (/^(?:#|javascript:)?$/i.test(raw.trim())) return "";
      return String(el.href).split("?")[0];
    }
    function pathOf(el) {
      const parts = [];
      for (let e = el; e && parts.length < 160; ) {
        if (e !== el && e.id) {
          parts.push("#", String(e.id).replace(/\d+/g, "#"));
          break;
        }
        let index = 0;
        for (
          let p = e.previousElementSibling;
          p && index < 2048;
          p = p.previousElementSibling
        )
          if (p.localName === e.localName) index++;
        parts.push(e.localName, index);
        const next = e.parentElement;
        if (!next && e.getRootNode?.()?.host) parts.push("shadow");
        e = next || e.getRootNode?.()?.host;
      }
      return parts.join("/");
    }
    const kindOf = (el) =>
      el === root && scrolling
        ? "viewport"
        : el.localName +
          (el.localName === "input" ? ":" + el.type : "") +
          (el.isContentEditable ? ":edit" : "");

    // Each clue is a separate checksum. Another engine can then tell which
    // of them still hold, where a single checksum could only say no.
    const KIND = 0,
      ID = 1,
      TEST = 2,
      NAME = 3,
      LABEL = 4,
      HREF = 5,
      PATH = 6;
    function describe(el) {
      if (el === root && scrolling)
        return [hint("viewport"), NONE, NONE, NONE, NONE, NONE, NONE];
      return [
        hint(kindOf(el)),
        hint(el.id),
        hint(testOf(el)),
        hint(el.getAttribute("name")),
        scrolling ? NONE : hint(labelOf(el)),
        hint(destination(el)),
        hint(pathOf(el)),
      ];
    }
    // Zero means a different control. A shared id alone never outweighs a
    // button that says something else.
    function score(mine, theirs) {
      if (!equal(mine[KIND], theirs[KIND])) return 0;
      if (equal(mine[KIND], hint("viewport")) && scrolling) return 9;
      const same = (i) => !blank(theirs[i]) && equal(mine[i], theirs[i]);
      let total = 0;
      if (same(ID)) total += 4;
      if (same(TEST)) total += 5;
      if (same(NAME)) total += 2;
      if (same(HREF)) total += 4;
      if (same(PATH)) total += 3;
      if (same(LABEL)) total += 5;
      else if (
        !(blank(mine[LABEL]) && blank(theirs[LABEL])) &&
        !same(HREF)
      )
        total -= 6;
      return total;
    }
    const ENOUGH = 3;

    function boxOf(el) {
      return el === root && scrolling
        ? { left, top: above, width, height }
        : el.getBoundingClientRect();
    }
    function visible(el) {
      const box = boxOf(el);
      return (
        box.width > 0 &&
        box.height > 0 &&
        view.getComputedStyle(el).visibility !== "hidden"
      );
    }

    // A matching control first, from every clue at once. Two equally good
    // answers keep the order they have on the page.
    function search(want, usable) {
      const wantsKind = want.keys[KIND];
      let best = 0,
        found = [];
      const consider = (el) => {
        const total = score(describe(el), want.keys);
        if (total < ENOUGH || total < best || !usable(el)) return;
        if (total > best) found = [];
        best = total;
        found.push(el);
      };
      const kinds = new Map();
      const pool = everything((el) => {
        const kind = kindOf(el);
        let fits = kinds.get(kind);
        if (fits === undefined) {
          fits = equal(hint(kind), wantsKind);
          kinds.set(kind, fits);
        }
        return fits;
      });
      for (const el of pool) consider(el);
      if (found.length < 2) return found[0] ?? null;
      const [nth, of] = want.nth;
      if (of === found.length) return found[nth];
      // The same link can appear in a header and a footer. Take the one
      // closest to where the other page shows it.
      const aim = point(want.spot);
      const away = (el) => {
        const box = boxOf(el);
        return Math.hypot(
          box.left + box.width / 2 - aim.x,
          box.top + box.height / 2 - aim.y,
        );
      };
      return found.reduce((a, b) => (away(b) < away(a) ? b : a));
    }

    const CONSENT =
      /onetrust|ot-sdk|cookie|didomi|usercentrics|uc-banner|sp_message|sp_choice|truste|trustarc|qc-cmp|fc-consent|consent|gdpr|privacy|datenschutz|\bcmp\b/i;
    // Dialogs about cookies open at their own pace in each engine. The app
    // may wait longer for one of these than for an ordinary button.
    function aboutConsent(el) {
      if (guidePort !== undefined) return false;
      if (CONSENT.test(view.location.hostname)) return true;
      if (!top && CONSENT.test(view.location.pathname)) return true;
      for (let e = el, depth = 0; e && depth < 24; e = up(e), depth++) {
        if (e === doc.body) break;
        const className = e.getAttribute("class") || "";
        if (CONSENT.test(e.id + " " + className.slice(0, 200))) return true;
        if (
          e.matches("dialog,[role=dialog],[role=alertdialog]") &&
          CONSENT.test(labelOf(e))
        )
          return true;
      }
      return false;
    }

    // Passwords, one-time codes and card details stay where they are typed.
    const SECRET =
      /pass(?:word|code|phrase|wd)|wachtwoord|passwort|cardn|ccnum|creditcard|cc(?:name|exp|csc)|cv[cv]2?$|csc$|securitycode|onetime|otp|^pin(?:code|number)?$|verificationcode|iban/i;
    function secret(el) {
      if (!el || el.nodeType === 9) return false;
      if (el.localName === "input" && /^(?:password|file)$/.test(el.type))
        return true;
      const complete = (el.getAttribute("autocomplete") || "").toLowerCase();
      if (
        /(?:^|\s)(?:cc-[a-z-]+|one-time-code|current-password|new-password)(?:\s|$)/.test(
          complete,
        )
      )
        return true;
      if (!editable(el)) return false;
      const style = view.getComputedStyle(el);
      if (style.webkitTextSecurity && style.webkitTextSecurity !== "none")
        return true;
      return [
        el.id,
        el.getAttribute("name"),
        el.getAttribute("aria-label"),
        el.getAttribute("placeholder"),
      ].some((v) => v && SECRET.test(v.replace(/[-_\s]+/g, "")));
    }
    const formOf = (el) => el.form || closest(el, "form");
    // One pane holds the password. Sending the other panes' copies of that
    // form would only submit an incomplete sign-in or payment.
    function guarded(el) {
      const form = formOf(el);
      if (!form) return false;
      for (const field of form.querySelectorAll("input"))
        if (secret(field)) return true;
      return false;
    }
    const submits = (el) =>
      (el.localName === "button" && !!el.form && el.type === "submit") ||
      (el.localName === "input" && /^(?:submit|image)$/.test(el.type));

    const switched = (el) =>
      el.localName === "label" && el.control ? el.control : el;
    const optionKey = (option) =>
      hint("option " + (option.textContent || "").trim());
    // Where a switch stands, so a click can't turn it the wrong way in a
    // pane that already has it right.
    function stateOf(el) {
      const item = switched(el);
      if (item.localName === "select")
        return item.selectedIndex < 0
          ? NONE
          : optionKey(item.options[item.selectedIndex]);
      const parts = [];
      if (
        item.localName === "input" &&
        /^(?:checkbox|radio)$/.test(item.type)
      )
        parts.push("checked", item.checked, item.indeterminate);
      for (const name of [
        "aria-expanded",
        "aria-pressed",
        "aria-checked",
        "aria-selected",
      ])
        if (item.hasAttribute(name)) parts.push(name, item.getAttribute(name));
      if (
        item.localName === "summary" &&
        item.parentElement?.localName === "details"
      )
        parts.push("open", item.parentElement.open);
      return parts.length ? hint(parts.join()) : NONE;
    }
    const disabled = (el) =>
      switched(el).matches(":disabled,[aria-disabled=true]") ||
      !!closest(el, "[inert]");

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
    const scrolls = (el) => {
      if (el === root) return true;
      if (!(extent(el) > 0)) return false;
      const style = view.getComputedStyle(el);
      return /^(?:auto|scroll|overlay)$/.test(
        horizontal ? style.overflowX : style.overflowY,
      );
    };
    function region(leaf) {
      for (let e = leaf; e && e !== root; e = up(e)) if (scrolls(e)) return e;
      return root;
    }
    // Only a finger that already crossed Android's drag threshold can
    // request a pan. Controls and custom gestures need exact drag hits.
    function canPan(leaf, scroller) {
      if (
        closest(leaf, SOLID + ",canvas,[onpointerdown],[ontouchstart]") &&
        !closest(leaf, "a[href],button,label,summary,[role=button],[role=link]")
      )
        return false;
      const axis = horizontal ? "pan-x" : "pan-y";
      for (let e = leaf; e; e = up(e)) {
        const style = view.getComputedStyle(e);
        const touch = style.touchAction || "auto";
        if (
          touch !== "auto" &&
          touch !== "manipulation" &&
          !touch.split(" ").includes(axis)
        )
          return false;
        if (e === scroller) {
          const overflow = horizontal ? style.overflowX : style.overflowY;
          return overflow !== "hidden" && overflow !== "clip";
        }
      }
      return true;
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
        typeof el.setRangeText !== "function" ||
        secret(el) ||
        [
          el.id,
          el.getAttribute("name"),
          el.getAttribute("aria-label"),
          el.getAttribute("placeholder"),
        ].some(
          (v) =>
            v &&
            /secret|username|login|credit|card|token/i.test(
              v.replace(/[-_\s]+/g, ""),
            ),
        )
      )
        return false;
      for (let e = el; e; e = up(e)) {
        const style = view.getComputedStyle(e);
        if (style.opacity === "0" || style.visibility === "hidden")
          return false;
      }
      return el.value === "";
    }

    function activeField() {
      let active = doc.activeElement || doc.body;
      for (let depth = 0; active?.shadowRoot?.activeElement && depth < 16; depth++)
        active = active.shadowRoot.activeElement;
      return active;
    }
    const idle = (el) => !el || el === doc.body || el === doc.documentElement;

    // The question belongs to a page inside this one. Say which, and where
    // it sits, so the app can ask there and translate the answer back.
    function into(frame, p) {
      const box = frame.getBoundingClientRect();
      const style = view.getComputedStyle(frame);
      const px = (v) => parseFloat(v) || 0;
      // A scaled frame keeps its own coordinates. Use the drawn size.
      const kx = frame.offsetWidth ? box.width / frame.offsetWidth : 1;
      const ky = frame.offsetHeight ? box.height / frame.offsetHeight : 1;
      const x0 = box.left + (px(style.borderLeftWidth) + px(style.paddingLeft)) * kx;
      const y0 = box.top + (px(style.borderTopWidth) + px(style.paddingTop)) * ky;
      const inner = {
        left: x0,
        top: y0,
        width:
          box.width -
          (px(style.borderLeftWidth) +
            px(style.borderRightWidth) +
            px(style.paddingLeft) +
            px(style.paddingRight)) * kx,
        height:
          box.height -
          (px(style.borderTopWidth) +
            px(style.borderBottomWidth) +
            px(style.paddingTop) +
            px(style.paddingBottom)) * ky,
      };
      if (!(inner.width > 0 && inner.height > 0)) return fail("Layout");
      const index = listed(view, frame.contentWindow);
      return {
        id,
        frame: {
          index,
          width: Math.round(Math.min(65535, inner.width / kx)),
          height: Math.round(Math.min(65535, inner.height / ky)),
        },
        area: extentOf(inner),
        at: {
          x: fraction((p.x - inner.left) / inner.width),
          y: fraction((p.y - inner.top) / inner.height),
        },
        target: report(frame, p, box),
      };
    }

    const FLAG = { secret: 1, guard: 2, consent: 4, select: 8, labelled: 16 };
    function report(el, p, box) {
      const keys = describe(el);
      const press = purpose === "Press" || purpose === "Frame";
      let nth = [0, 0];
      if (press && !expected && !scrolling) {
        // Equal apart from the place in the tree.
        const best = score(keys, keys) - 3;
        const same = everything(
          (other) => other.localName === el.localName,
        ).filter(
          (other) =>
            other === el ||
            (score(describe(other), keys) >= best && visible(other)),
        );
        const index = same.indexOf(el);
        if (index >= 0 && same.length < 65535) nth = [index, same.length];
      }
      let flags = 0;
      if (!scrolling) {
        if (secret(el)) flags |= FLAG.secret;
        if ((keyboard || submits(el)) && guarded(el)) flags |= FLAG.guard;
        if (press && aboutConsent(el)) flags |= FLAG.consent;
        if (switched(el).localName === "select") flags |= FLAG.select;
        if (keys.slice(ID, PATH).some((k) => !blank(k))) flags |= FLAG.labelled;
      }
      // Where the point sits in the named elements around it, nearest first.
      // Only used when nothing on the other page carries the same clues.
      const nest = [];
      if (press && !expected && !scrolling) {
        for (let e = up(el); e && nest.length < 3; e = up(e)) {
          if (!e.id && !testOf(e) && !e.getAttribute("role")) continue;
          const outer = e.getBoundingClientRect();
          if (!(outer.width > 0 && outer.height > 0)) continue;
          nest.push({
            key: nestKey(e),
            at: {
              x: fraction((p.x - outer.left) / outer.width),
              y: fraction((p.y - outer.top) / outer.height),
            },
          });
        }
      }
      return {
        origin,
        keys,
        nth,
        spot: fractions(p),
        within: {
          x: fraction((p.x - box.left) / (box.width || 1)),
          y: fraction((p.y - box.top) / (box.height || 1)),
        },
        state: scrolling ? NONE : stateOf(el),
        flags,
        nest,
        offset: 0,
      };
    }
    function nestKey(el) {
      return hint(
        [el.localName, el.id, testOf(el), el.getAttribute("role")].join("|"),
      );
    }
    const found = (el, p, box, extra) => ({
      id,
      result: {
        Ok: {
          at: fractions(p),
          area: extentOf(box),
          target: { ...report(el, p, box), ...extra },
        },
      },
    });

    // Aim at the same part of a control. A link that wraps over two lines
    // has corners that belong to other text. Try its middle and its lines
    // before giving up, and bring it into view once if it is below the fold.
    function aim(el, within, reveal) {
      const owns = (p) => {
        const leaf = leafAt(p);
        return !!leaf && (holds(el, leaf) || control(leaf) === el);
      };
      for (let turn = 0; turn < (reveal ? 2 : 1); turn++) {
        const box = boxOf(el);
        const spots = [
          {
            x: box.left + box.width * (within.x / 65535),
            y: box.top + box.height * (within.y / 65535),
          },
          { x: box.left + box.width / 2, y: box.top + box.height / 2 },
        ];
        const lines = el.getClientRects?.() ?? [];
        for (let i = 0; i < Math.min(lines.length, 16); i++)
          spots.push({
            x: lines[i].left + lines[i].width / 2,
            y: lines[i].top + lines[i].height / 2,
          });
        for (const fx of [0.15, 0.85])
          for (const fy of [0.25, 0.75])
            spots.push({
              x: box.left + box.width * fx,
              y: box.top + box.height * fy,
            });
        const p = spots.find((spot) => inside(spot) && owns(spot));
        if (p) return { p, box };
        if (turn === 0 && reveal)
          el.scrollIntoView?.({
            block: "center",
            inline: "nearest",
            behavior: "instant",
          });
      }
      return null;
    }

    if (sampling) return sample();
    if (keyboard) return focusSame();
    if (choosing) return choose();
    if (align) return lineUp();
    return expected ? follow() : lead();

    // The pane in front. Describe what is under the pointer, nothing more.
    function lead() {
      const p = point(at);
      const leaf = leafAt(p);
      // A scrollbar or an empty edge. The click still goes to this pane.
      if (!leaf) return fail("Layout");
      if (leaf.matches(FRAMES)) return into(leaf, p);
      if (scrolling) {
        const scroller = region(leaf);
        if (pan && (!canPan(leaf, scroller) || !extent(scroller)))
          return fail("Control");
        return found(scroller, p, boxOf(scroller), {
          offset: positionOf(scroller),
        });
      }
      const el = control(leaf);
      const box = el.getBoundingClientRect();
      if (!(box.width > 0 && box.height > 0)) return fail("Layout");
      return found(el, p, box);
    }

    // Another pane. Find the same control, then a point that really hits it.
    function follow() {
      const press = purpose === "Press";
      const near = leafAt(point(expected.spot));
      if (purpose === "Frame") {
        const frames = near?.matches(FRAMES) ? near : null;
        const frame =
          frames && score(describe(frames), expected.keys) >= 7
            ? frames
            : search(expected, visible);
        if (!frame) return fail("Control");
        const box = frame.getBoundingClientRect();
        const middle = {
          x: box.left + box.width * (expected.within.x / 65535),
          y: box.top + box.height * (expected.within.y / 65535),
        };
        if (query.reveal && !inside(middle))
          frame.scrollIntoView?.({ block: "center", behavior: "instant" });
        return into(frame, middle);
      }
      if (scrolling) {
        let scroller = near && region(near);
        if (!scroller || score(describe(scroller), expected.keys) < ENOUGH)
          scroller = search(expected, scrolls);
        if (!scroller) return fail("Control");
        if (pan && !extent(scroller)) return fail("Control");
        const spot = aim(scroller, expected.within, false);
        if (!spot) return fail("Layout");
        if (pan && !canPan(leafAt(spot.p), scroller)) return fail("Control");
        return found(scroller, spot.p, spot.box, {
          offset: positionOf(scroller),
        });
      }
      // The same place usually holds the same control. Only look through
      // the whole page when it doesn't.
      let el = near && !near.matches(FRAMES) ? control(near) : null;
      if (!el || score(describe(el), expected.keys) < 8)
        el = search(expected, visible) ?? null;
      let spot = el && aim(el, expected.within, press);
      if (!el && press) {
        spot = estimate();
        el = spot?.el;
      }
      if (!el) return fail("Control");
      if (!spot) return fail("Layout");
      if (press && disabled(el)) return fail("Control");
      return found(el, spot.p, spot.box);
    }

    // Nothing carries the same clues. Use the same spot in the closest
    // element both pages name. A button that says something else is a
    // different button, whatever its position.
    function estimate() {
      for (const level of expected.nest ?? []) {
        const outer = everything(
          (el) => el.id || testOf(el) || el.getAttribute("role"),
        ).filter((el) => equal(nestKey(el), level.key) && visible(el));
        if (outer.length !== 1) continue;
        const box = outer[0].getBoundingClientRect();
        const p = {
          x: box.left + box.width * (level.at.x / 65535),
          y: box.top + box.height * (level.at.y / 65535),
        };
        const leaf = leafAt(p);
        if (!leaf || leaf.matches(FRAMES)) return null;
        const el = control(leaf);
        const mine = describe(el);
        if (
          !equal(mine[KIND], expected.keys[KIND]) ||
          !equal(mine[LABEL], expected.keys[LABEL])
        )
          return null;
        return { el, p, box: el.getBoundingClientRect() };
      }
      return null;
    }

    // Keys go to the focused element. Put focus on the same field first.
    function focusSame() {
      let active = activeField();
      if (!expected) {
        if (active?.matches?.(FRAMES)) {
          const box = active.getBoundingClientRect();
          return into(active, {
            x: box.left + box.width / 2,
            y: box.top + box.height / 2,
          });
        }
        if (idle(active)) active = doc.body || doc.documentElement;
      } else if (expected.keys.every(blank)) {
        // Nothing has focus in the leading pane. Leave a field here alone
        // rather than type a shortcut into it.
        if (!idle(active)) active.blur?.();
        active = doc.body || doc.documentElement;
      } else {
        const near =
          !idle(active) && score(describe(active), expected.keys) >= ENOUGH;
        const el = near ? active : search(expected, visible);
        if (!el) return fail("Control");
        if (secret(el)) return fail("Sensitive");
        if (disabled(el)) return fail("Control");
        if (el !== active) {
          el.focus?.();
          if (activeField() !== el && !holds(el, activeField()))
            return fail("Focus");
          if (typeof el.value === "string" && el.setSelectionRange) {
            try {
              el.setSelectionRange(el.value.length, el.value.length);
            } catch {
              // Number and e-mail fields have no selection.
            }
          }
          active = el;
        }
      }
      const box = active.getBoundingClientRect();
      const result = found(
        active,
        { x: box.left + box.width / 2, y: box.top + box.height / 2 },
        box,
      );
      if (idle(active))
        result.result.Ok.target.keys = [NONE, NONE, NONE, NONE, NONE, NONE, NONE];
      return result;
    }

    // A list opens outside the page, so its clicks can't be followed.
    // Compare which option ended up selected instead.
    function choose() {
      if (!expected) return fail("Interrupted");
      const el = search(expected, () => true);
      if (!el || secret(el)) return fail("Control");
      if (purpose === "Choose" && !equal(stateOf(el), expected.state)) {
        if (el.multiple || disabled(el)) return fail("Control");
        const options = [...el.options].slice(0, 4096);
        const index = options.findIndex(
          (o) => !o.disabled && equal(optionKey(o), expected.state),
        );
        if (index < 0) return fail("Control");
        el.selectedIndex = index;
        for (const type of ["input", "change"])
          el.dispatchEvent(new view.Event(type, { bubbles: true, composed: true }));
      }
      const box = el.getBoundingClientRect();
      return found(el, { x: box.left, y: box.top }, box);
    }

    // On a settled scroll, keep the same part of a named item in view.
    // Send only a checksum and two fractions. Never use a peer's name as
    // a selector, a click target or the identity of the scroll container.
    function lineUp() {
      let scroller;
      if (expected) scroller = search(expected, scrolls);
      else {
        const leaf = leafAt(point(at));
        scroller = leaf ? region(leaf) : root;
      }
      if (!scroller) return fail("Control");
      const box = boxOf(scroller);
      if (!(box.width > 0 && box.height > 0)) return fail("Layout");
      const start = horizontal ? "left" : "top";
      const size = horizontal ? "width" : "height";
      const length = extent(scroller);
      function anchorKey(el) {
        const test = testOf(el);
        const name = test || el.id;
        if (!name || name.length > 128) return null;
        return fingerprint(JSON.stringify([el.localName, !!test, name]));
      }
      function uniqueItem(key) {
        // Only scan small trees, even if a page has a million descendants.
        if (typeof doc.createTreeWalker !== "function") return null;
        const walker = doc.createTreeWalker(scroller, 1);
        let result = null;
        for (let i = 0; i <= 2048; i++) {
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
      function anchorRect(el) {
        if (!el || el === scroller || region(el) !== scroller) return null;
        // Only simple flow geometry gives a one-to-one mapping between
        // scroll pixels and the distance an item moves in the viewport.
        let depth = 0;
        let within = true;
        for (let e = el; e; e = up(e)) {
          if (e === scroller) within = false;
          if (++depth > 48) return null;
          const style = view.getComputedStyle(e);
          if (
            /^(?:fixed|sticky)$/.test(style.position) ||
            (within && style.position === "absolute") ||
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
        const across = {
          x: Math.max(left, Math.min(left + width - 1, box.left + box.width / 2)),
          y: Math.max(above, Math.min(above + height - 1, box.top + box.height / 2)),
        };
        const leaf = leafAt(
          horizontal ? { x: center, y: across.y } : { x: across.x, y: center },
        );
        if (!leaf || region(leaf) !== scroller) return;
        let depth = 0;
        for (let e = leaf; e && e !== scroller; e = up(e)) {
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
      if (!measuring && expected) {
        if (!length && expected.offset !== 0) return fail("Layout");
        let goal = (expected.offset / 32767) * length;
        if (
          expected.anchor &&
          expected.offset &&
          Math.abs(expected.offset) < 32767
        ) {
          const anchor = expected.anchor;
          const rect = anchorRect(uniqueItem(anchor.key));
          if (rect) {
            const item = rect[start] + (anchor.item / 65535) * rect[size];
            const line = box[start] + (anchor.viewport / 65535) * box[size];
            const sign = Math.sign(expected.offset);
            const adjusted = sign * (scroller[pos] + item - line);
            goal = sign * Math.max(0, Math.min(length, adjusted));
          }
        }
        if (Math.abs(scroller[pos] - goal) > 1) {
          scroller.scrollTo({ [start]: goal, behavior: "instant" });
        }
      }
      const offset = positionOf(scroller);
      const extra = { offset };
      if ((measuring || !expected) && offset && Math.abs(offset) !== 32767) {
        const anchor = visibleItem(0.5) || visibleItem(0.25);
        if (anchor) extra.anchor = anchor;
      }
      return found(
        scroller,
        { x: box.left + box.width / 2, y: box.top + box.height / 2 },
        box,
        extra,
      );
    }

    function sample() {
      const active = activeField();
      const p = point(at);
      let el;
      if (expected && !inserting) el = search(expected, visible);
      else el = leafAt(p);
      if (!el) return fail(expected ? "Control" : "Layout");
      if (!emptyField(el)) return fail("Sensitive");
      const spot = inserting
        ? { p, box: el.getBoundingClientRect() }
        : aim(el, expected?.within ?? { x: 32768, y: 32768 }, false);
      if (!spot) return fail("Layout");
      if (!expected) spot.p = p;
      if (inserting) {
        if (score(describe(el), expected.keys) < ENOUGH) return fail("Control");
        // Revalidate after the page handles beforeinput. It can veto,
        // populate, cover or replace the field synchronously. Do not send a
        // click, move focus, submit a form or run an arbitrary key event.
        const address = doc.URL;
        const event = (type) =>
          new view.InputEvent(type, {
            inputType: "insertText",
            data: example,
            bubbles: true,
            composed: true,
            cancelable: type === "beforeinput",
          });
        const input = event("input");
        if (!el.dispatchEvent(event("beforeinput"))) return fail("Control");
        if (doc.URL !== address) return fail("Page");
        if (activeField() !== active) return fail("Focus");
        if (leafAt(p) !== el) return fail("Layout");
        if (!emptyField(el)) return fail("Sensitive");
        if (score(describe(el), expected.keys) < ENOUGH) return fail("Control");
        el.setRangeText(example, 0, 0, "end");
        el.dispatchEvent(input);
        if (el.value !== example) return fail("Control");
      }
      return found(el, spot.p, spot.box);
    }
  } catch {
    return fail("Layout");
  }
}
