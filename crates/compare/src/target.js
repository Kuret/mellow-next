// The questions of a linked comparison, answered inside the page's engine.
// The caller runs this where the page's own scripts can't reach it, asks one
// document at a time and passes the same `memory` for the life of that
// document. Keep the input numeric and the result free of page text, URLs
// and DOM references. Every loader puts the lists of words.json in front of
// this, as `mellowWords`. The Ladybird helper reads the same file.
function mellowTarget(doc, query, guidePort, memory = {}) {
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

    // A page can name an image "body" or a form field "matches", and so hide
    // the property of that name. Read those from the prototypes instead.
    const natives = new Map();
    function native(kinds, name) {
      const key = kinds + name;
      if (!natives.has(key)) {
        const from = kinds
          .map((kind) => view[kind]?.prototype)
          .find((proto) => proto && Object.hasOwn(proto, name));
        natives.set(key, from && Object.getOwnPropertyDescriptor(from, name));
      }
      return natives.get(key);
    }
    function read(kinds, node, name, args) {
      const own = native(kinds, name);
      if (own?.get) return own.get.call(node);
      const value = own ? own.value : node[name];
      return typeof value === "function" ? value.apply(node, args) : value;
    }
    const PAGE = ["Document", "HTMLDocument", "Node"];
    const PART = ["Element", "HTMLElement", "Node"];
    const page = (name, ...args) => read(PAGE, doc, name, args);
    const part = (el, name, ...args) => read(PART, el, name, args);
    const body = page("body");
    if (!page("documentElement")) return fail("Page");
    // Some callers only ever reach the page itself. Without their word that
    // this is the right document, an answer about a frame would be a guess.
    if (query.frame?.length && !memory.frames) return fail("Page");

    // Ever since the first question, count what the user does here and keep
    // in mind which fields once held a password. Showing it changes the type.
    if (!memory.page) {
      const any = () => Math.floor(Math.random() * 4294967296);
      memory.page = [any(), any()];
      memory.beat = 0;
      memory.passwords = new WeakSet();
      const heard = (event) => {
        if (event.isTrusted) memory.beat = (memory.beat + 1) % 4294967296;
      };
      for (const type of ["keydown", "input", "paste", "compositionend"])
        view.addEventListener?.(type, heard, {
          capture: true,
          passive: true,
          mozSystemGroup: true,
        });
      if (view.MutationObserver) {
        memory.watch = new view.MutationObserver((changes) => {
          for (const { target, oldValue } of changes)
            if (/^password$/i.test(oldValue ?? "")) memory.passwords.add(target);
        });
        memory.watch.observe(doc, {
          subtree: true,
          attributes: true,
          attributeFilter: ["type"],
          attributeOldValue: true,
        });
      }
    }
    for (const field of page("querySelectorAll", "input[type=password]"))
      memory.passwords.add(field);
    // The answer to a press names a point, and something can slide there before
    // the press arrives. So look once more at the moment it does. A press that
    // would land on something else never reaches the page.
    // Ladybird's helper does this part by itself.
    if (!memory.guard) {
      const near = (event, p) =>
        Math.abs(event.clientX - p.x) <= 2 && Math.abs(event.clientY - p.y) <= 2;
      memory.guard = (event) => {
        if (!event.isTrusted) return;
        const { type, timeStamp: now } = event;
        const begins = type === "pointerdown";
        const down = begins || type === "mousedown";
        if (begins) memory.stopped = memory.held = null;
        const armed = memory.armed;
        if (armed && down) {
          // Nobody else presses anything in a pane that follows, so this is
          // the press that the answer was for, wherever it lands. An answer
          // can also stay without one. The user may have this pane by then.
          if (now - armed.at < armed.lasts || (armed.stays && near(event, armed.p)))
            memory.held = { ...armed, down: { x: event.clientX, y: event.clientY } };
          memory.armed = null;
        }
        // A finger only clicks when it is up again, and the page can have moved
        // by then. A mouse that let go elsewhere clicks nothing that matters,
        // and a click with a key has no place.
        const held = memory.held;
        if (held && (down || (type === "click" && event.detail !== 0 && near(event, held.down)))) {
          const fits = held.takes(event, down);
          // What the page took away on the first touch did get it.
          memory.landed = fits || (!begins && held.gone());
          if (!fits) {
            memory.stopped = type === "click" ? now : Infinity;
            memory.held = null;
          }
        }
        if (memory.held && type === "pointerup" && event.pointerType === "touch")
          memory.held.due = now + 400;
        if (type === "click") memory.held = null;
        // Nothing of that press counts, up to the click at its end.
        if (!memory.stopped || now > memory.stopped) return;
        if (/up$|end$/.test(type)) memory.stopped = now + 1000;
        if (event.cancelable) event.preventDefault();
        event.stopImmediatePropagation();
      };
      const passive = (type) => /^touch/.test(type);
      for (const type of [
        "pointerdown",
        "touchstart",
        "mousedown",
        "pointerup",
        "touchend",
        "mouseup",
        "click",
      ])
        view.addEventListener?.(type, memory.guard, { capture: true, passive: passive(type) });
    }
    // So far that part.
    // The app asks afterwards if its press got there.
    if (purpose === "Release") {
      if (memory.armed) return fail("Interrupted");
      if (memory.landed === false) return fail("Layout");
      const clicks = memory.held?.due > (view.performance?.now() ?? 0);
      return fail(clicks ? "Interrupted" : "Paused");
    }
    // What was read around a field only holds for keys that follow directly.
    // A click in between can have put another message or contact there.
    if (purpose !== "Keyboard") memory.named = memory.field = undefined;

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

    const root = page("scrollingElement") || page("documentElement");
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

    // What fields, buttons and cookie dialogs are called.
    const FOLDED = { ł: "l", ø: "o", ı: "i", ß: "ss", æ: "ae", đ: "d" };
    const fold = (text) =>
      text
        .normalize("NFD")
        .replace(/[\u0300-\u036f]/g, "")
        .normalize("NFC")
        .replace(/[łŁøØıßæÆđĐ]/g, (c) => FOLDED[c] ?? FOLDED[c.toLowerCase()]);
    const lists = new Map();
    function list(name) {
      if (!lists.has(name)) lists.set(name, mellowWords[name].join("|").split("|").map(fold));
      return lists.get(name);
    }
    // "utm_*" stands for everything that starts with it.
    const fits = (name, value) =>
      list(name).some((item) =>
        item.endsWith("*")
          ? value.startsWith(item.slice(0, -1))
          : item.startsWith("*")
            ? value.endsWith(item.slice(1))
            : value === item,
      );
    const simple = (text, limit = 200) => fold(String(text).slice(0, limit));
    const plain = (text) => simple(text).toLowerCase().replace(/[^\p{L}\p{N}]+/gu, "");
    // "txtPass", "user-pass" and "Pass 2" all hold the word "pass".
    const wordsOf = (text, limit) =>
      simple(text, limit)
        .replace(/(\p{Ll})(\p{Lu})/gu, "$1 $2")
        .toLowerCase()
        .split(/[^\p{L}]+/u)
        .filter(Boolean);
    // Any of these words or phrases is in the text. "=ok" has to be all of it.
    function says(names, text) {
      const line = wordsOf(text, 4000).join(" ");
      return names.some((name) =>
        list(name).some((item) =>
          item[0] === "="
            ? line === item.slice(1)
            : /^[a-z ]+$/.test(item)
              ? ` ${line} `.includes(` ${item} `)
              : line.includes(item),
        ),
      );
    }

    // Follow the tree as it is drawn, through open shadow roots and slots.
    const up = (el) =>
      part(el, "assignedSlot") ||
      part(el, "parentElement") ||
      part(el, "getRootNode")?.host ||
      null;
    function closest(el, selector) {
      for (let e = el; e; e = up(e))
        if (part(e, "matches", selector)) return e;
      return null;
    }
    function holds(outer, el) {
      for (let e = el; e; e = up(e)) if (e === outer) return true;
      return false;
    }
    // Gecko's own code can look into a closed one. It also sees the parts
    // that the browser itself made for a field. Those aren't the page's.
    const shadow = (el) =>
      part(el, "shadowRoot") ||
      (/-/.test(part(el, "localName") ?? "") && el.openOrClosedShadowRoot) ||
      null;
    function leafAt(p) {
      if (!inside(p)) return null;
      let leaf = page("elementFromPoint", p.x, p.y);
      for (let depth = 0; leaf && shadow(leaf) && depth < 16; depth++) {
        const inner = shadow(leaf).elementFromPoint?.(p.x, p.y);
        if (!inner || inner === leaf) break;
        leaf = inner;
      }
      return leaf;
    }
    // Every element that passes a cheap test, in the order of the page. On a
    // page too large to read, nothing can be said about what is left.
    function everything(wanted) {
      const found = [];
      const trees = [null];
      let budget = 60000;
      for (let i = 0; i < trees.length; i++) {
        const all = trees[i]
          ? trees[i].querySelectorAll("*")
          : page("querySelectorAll", "*");
        for (const el of all) {
          if (--budget < 0) return Object.assign(found, { cut: true });
          if (wanted(el)) found.push(el);
          const inner = shadow(el);
          if (inner) trees.push(inner);
        }
      }
      return found;
    }

    const FRAMES = "iframe,frame,embed,object";
    // An object can also be a picture.
    const frames = (el) =>
      !!el?.matches?.(FRAMES) && (el.localName !== "object" || !!el.contentWindow);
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
        .slice(0, 200);
    // What a control says it does. Never read a value the user could have
    // typed. "Delete 3 items" is not "Delete 300 items".
    function labelOf(el) {
      const said = el.getAttribute("aria-label");
      if (said?.trim()) return tidy(said);
      const ref = el.getAttribute("aria-labelledby");
      const title =
        ref && el.getRootNode?.()?.getElementById?.(ref.split(/\s/)[0]);
      if (title?.textContent?.trim()) return tidy(title.textContent);
      if (el.localName === "input" && /^(?:button|submit|reset)$/.test(el.type))
        return tidy(String(el.value || el.type));
      if (el.localName === "input" && el.type === "image")
        return tidy(el.getAttribute("alt") || el.getAttribute("title") || el.value || "");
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
          iconOf(el),
      );
    }
    // A bin and a pencil are different buttons, even without a word.
    function iconOf(el) {
      const use = el.querySelector("use")?.getAttribute("href");
      const drawn = el.querySelector("path")?.getAttribute("d");
      return use || drawn ? "icon " + (use || drawn) : "";
    }
    const testOf = (el) =>
      el.getAttribute("data-testid") ||
      el.getAttribute("data-test") ||
      el.getAttribute("data-test-id") ||
      el.getAttribute("data-qa") ||
      el.getAttribute("data-cy");
    function address(raw) {
      try {
        const url = new URL(raw, doc.baseURI || doc.URL);
        const query = url.search
          .slice(1)
          .split("&")
          .filter((item) => item && !fits("tracking", item.split("=")[0]));
        return [url.origin, url.pathname, query.sort().join("&"), url.hash].join("|");
      } catch {
        return String(raw);
      }
    }
    // Where a control leads. Two that lead elsewhere are never the same.
    function destination(el) {
      if (/^(?:a|area)$/.test(el.localName) && el.hasAttribute("href")) {
        const raw = el.getAttribute("href");
        return /^\s*(?:#|javascript:.*)?$/i.test(raw) ? "" : address(raw);
      }
      if (/^(?:iframe|frame|embed|object)$/.test(el.localName)) {
        const raw = el.getAttribute("src") || el.getAttribute("data") || "";
        // Consent and payment frames carry a session in their query.
        return raw && address(raw).split("|").slice(0, 2).join("|");
      }
      const form = submits(el) && el.form;
      if (!form) return "";
      const action = el.getAttribute("formaction") || part(form, "getAttribute", "action");
      const value = el.localName === "button" ? el.getAttribute("value") : "";
      return action || value ? "form " + address(action || "") + " " + (value || "") : "";
    }
    // How many siblings of the same name come before it. Lists can be long,
    // so count on from the nearest one whose place is known.
    const places = new Map();
    function placeOf(el, name) {
      let index = 0;
      for (
        let p = part(el, "previousElementSibling");
        p && index < 2048;
        p = part(p, "previousElementSibling")
      ) {
        if (part(p, "localName") !== name) continue;
        const known = places.get(p);
        index += 1 + (known ?? 0);
        if (known !== undefined) break;
      }
      index = Math.min(index, 2048);
      places.set(el, index);
      return index;
    }
    function pathOf(el) {
      const parts = [];
      for (let e = el; e && parts.length < 160; ) {
        const id = part(e, "id");
        const name = part(e, "localName");
        if (e !== el && id) {
          parts.push("#", String(id).replace(/\d+/g, "#"));
          break;
        }
        parts.push(name, placeOf(e, name));
        const next = part(e, "parentElement");
        const host = next ? null : part(e, "getRootNode")?.host;
        if (host) parts.push("shadow");
        e = next || host;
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
    // Enough to tell lists and pages apart, which only ever scroll. Nothing
    // gets a click or a key on the strength of a score.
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

    // The same kind of control that says the same and leads to the same.
    const strict = (mine, want) =>
      [KIND, LABEL, HREF].every((i) => equal(mine[i], want[i]));
    const nameless = (keys) => keys.slice(ID, PATH).every(blank);
    const climb = (el, levels) => {
      for (let i = 0; el && i < levels; i++) el = up(el);
      return el;
    };
    // With `loose`, also one that leads somewhere else.
    function alike(keys, loose) {
      const kinds = new Map();
      const all = everything((el) => {
        const kind = kindOf(el);
        let fits = kinds.get(kind);
        if (fits === undefined) {
          fits = equal(hint(kind), keys[KIND]);
          kinds.set(kind, fits);
        }
        return fits;
      });
      if (all.cut) return [];
      // Its place in the page takes long to describe. Look at that later, and
      // only for what says the same.
      const same = all.filter((el) => {
        if (loose) return equal(hint(labelOf(el)), keys[LABEL]);
        if (el === root && scrolling) return strict(describe(el), keys);
        const label = scrolling ? NONE : hint(labelOf(el));
        return equal(label, keys[LABEL]) && equal(hint(destination(el)), keys[HREF]);
      });
      // A box around nothing but the control is not a second one.
      const around = new Set();
      for (const el of same)
        for (let e = up(el); e && !around.has(e); e = up(e)) around.add(e);
      // A field with another name is another field. What says nothing and
      // leads nowhere is only the same in the same place. An id is no help:
      // frameworks number those by position.
      const has = (i) => !blank(keys[i]);
      const silent = !has(LABEL) && !has(HREF);
      return same.filter((el) => {
        if (around.has(el)) return false;
        const field = part(el, "matches", FIELDS);
        const mine = describe(el);
        if (field && has(NAME)) return blank(mine[NAME]) || equal(mine[NAME], keys[NAME]);
        return !silent || equal(mine[PATH], keys[PATH]);
      });
    }

    // What surrounds a control says what it is about: "Delete" next to one
    // order is not "Delete" next to another. Read a block the way a person
    // does, without the control itself. Leave out what differs between two
    // visits to the same page: spacing, sessions in links, and pictures that
    // still have to load.
    const SILENT =
      "script,style,noscript,template,head,link,meta,option,datalist,[hidden]";
    const PRESSED = "button,summary,[role=button],input";
    const letters = (text) => (text.match(/[\p{L}\p{N}]/gu) ?? []).length;
    function pictureOf(el) {
      const given = [
        "data-src",
        "data-original",
        "data-lazy-src",
        "data-srcset",
        "src",
        "poster",
      ]
        .map((name) => el.getAttribute(name)?.trim().split(/[\s,]/)[0])
        .find((raw) => raw && !/^(?:data|blob):/i.test(raw));
      if (given) {
        const [home, path, query] = address(given).split("|");
        const rest = (query ?? "")
          .split("&")
          .filter((item) => item && !fits("sizes", item.split("=")[0]));
        return [home, path, rest.join("&")].join("|");
      }
      // A short one is a placeholder for a picture that comes later.
      const raw = el.getAttribute("src") ?? "";
      return raw.length >= 200 ? raw : null;
    }
    // The page a link leads to. Long values in its query are often for this
    // visit only. Short numbers name an item.
    function leadsTo(raw) {
      const [home, path, query] = address(raw).split("|");
      const items = (query ?? "").split("&").filter((item) => /=\d{1,12}$/.test(item));
      return path === undefined ? "" : [home, path, items.join("&")].join("|");
    }
    function content(block, own, plainly) {
      const words = [];
      const pictures = [];
      const values = [];
      let amount = 0;
      let pending = false;
      let budget = 60000;
      const say = (text, counts) => {
        words.push(text);
        if (counts) amount += letters(text);
      };
      const picture = (el) => {
        const found = pictureOf(el);
        if (found === null) pending = true;
        else pictures.push(found);
      };
      (function walk(node, counts) {
        if (--budget < 0) return;
        if (node.nodeType === 3) return say(node.data, counts);
        if (node.nodeType === 1) {
          const el = node;
          const tag = part(el, "localName");
          const get = (name) => part(el, "getAttribute", name);
          if (el === own) {
            say(" \u2022 ");
            // Its label can leave out what it shows itself. What is typed
            // or chosen in it is something else.
            if (part(el, "matches", "input,select") || editable(el)) return;
          } else if (part(el, "matches", SILENT)) return;
          say(" ");
          if (el !== own) {
            if (get("aria-label")) say(get("aria-label") + " ", counts);
            for (const name of plainly ? [] : PICKED)
              if ((get(name) ?? "false") !== "false") say(" " + name + "=" + get(name) + " ");
          }
          if (/url\(/.test(get("style") ?? "") && /background/.test(get("style")))
            pictures.push(get("style").match(/url\(["']?([^"')]{0,400})/)?.[1]);
          if (el !== own && part(el, "matches", FIELDS)) return fieldValue(el, tag, get, counts);
          if (tag === "a" && get("href")) say(" >" + leadsTo(get("href")) + " ");
          if (tag === "img" || tag === "video") {
            say((get("alt") ?? "") + " ", counts);
            if (tag === "img" || get("poster")) picture(el);
          }
          counts &&= el !== own && !part(el, "matches", PRESSED);
          for (const child of part(el, "shadowRoot")?.childNodes ?? [])
            walk(child, counts);
        }
        for (const child of part(node, "childNodes") ?? []) walk(child, counts);
        say(" ");
      })(block, true);
      // A field counts for what it shows. Nothing private is read, and what
      // the user put in an unknown field makes this block unlike any other.
      function fieldValue(el, tag, get, counts) {
        const type = tag === "input" ? el.type : "";
        if (type === "hidden") {
          const value = get("value") ?? "";
          if (/^\d{1,12}$/.test(value)) say(" =" + value + " ");
          return;
        }
        if (/^(?:button|submit|reset|image)$/.test(type)) {
          say(" " + (get("value") ?? get("alt") ?? "") + " ");
          return;
        }
        if (secret(el)) return say(" * ");
        say(" _" + (get("placeholder") ?? "") + " ");
        if (/^(?:checkbox|radio)$/.test(type)) {
          values.push(el.checked ? "on" : "off");
          return;
        }
        let value;
        if (tag === "select")
          value = el.options?.[el.selectedIndex]?.textContent?.trim() ?? "";
        else if (tag === "input" || tag === "textarea") value = String(el.value ?? "");
        else value = part(el, "textContent")?.trim() ?? "";
        if (!ordinary(el)) {
          const written = tag === "input" ? (get("value") ?? "") : "";
          value = value === written ? written : "changed " + memory.page.join();
        }
        values.push(value.replace(/\s+/g, " ").trim());
        if (counts) amount += letters(value);
      }
      const text = words.join("").replace(/\s+/g, " ").trim().toLowerCase();
      // Nobody can say that two pages are the same past what was read.
      const rest = budget < 0 || text.length > 20000 ? unlike() : "";
      return {
        amount,
        size: text.length,
        text: hint(rest || text || " "),
        pictures: pending ? NONE : hint(pictures.join(" ") || " "),
        values: hint(rest + values.join("\n") || " "),
      };
    }
    // Equal to nothing in another page.
    const unlike = () => "unlike " + memory.page.join();
    const PICKED = ["aria-selected", "aria-checked", "aria-pressed", "aria-current"];
    // Everything that is selected on the page, also far away from a control.
    // "Delete" in a toolbar is about the row that was chosen before.
    function chosen(el) {
      const item = switched(el);
      // What a field suggests comes and goes while someone types in it.
      const suggests =
        item.getAttribute("role") === "combobox" ||
        ["aria-controls", "aria-owns", "aria-activedescendant", "aria-autocomplete", "list"].some(
          (name) => item.hasAttribute(name),
        );
      const all = everything((e) =>
        part(
          e,
          "matches",
          "[aria-selected=true],[aria-checked=true],[aria-checked=mixed],input[type=checkbox],input[type=radio]",
        ),
      );
      if (all.cut) return hint(unlike());
      const said = [];
      for (const e of all) {
        if (e === item || holds(el, e)) continue;
        if (e.localName === "input" && !(e.checked && visible(e))) continue;
        const role = part(e, "getAttribute", "role");
        if (suggests && typed(item) && role === "option") continue;
        const label = labelOf(e);
        // The dots below pictures that change by themselves.
        if (role === "tab" && (!letters(label) || closest(e, TURNING))) continue;
        const row = closest(e, "tr,li,label,[role=row],[role=listitem],[role=option]") ?? e;
        said.push(label + "|" + tidy(part(row, "textContent") ?? ""));
      }
      return hint(said.sort().join("\n"));
    }
    const TURNING =
      "[aria-roledescription=carousel],[class*=carousel],[class*=slider],[class*=swiper],[class*=slick]";

    // The closest heading before a control, or the name of its dialog.
    const HEADING = "h1,h2,h3,h4,h5,h6,[role=heading],legend";
    const DIALOG = "dialog,[role=dialog],[role=alertdialog]";
    const nameOf = (el) => {
      const ref = el.getAttribute("aria-labelledby")?.split(/\s/)[0];
      const named = ref && part(el, "getRootNode")?.getElementById?.(ref);
      return tidy(el.getAttribute("aria-label") || named?.textContent || "");
    };
    let headings;
    function headingIn(block, el) {
      // Everything up to the control, in the order of the page.
      headings ??= everything((e) => part(e, "matches", HEADING));
      let last = null;
      for (const heading of headings)
        if (holds(block, heading) && !holds(heading, el) && before(heading, el))
          last = heading;
      return last ? tidy(part(last, "textContent") || "") : "";
    }
    function titleIn(block, el) {
      const dialog = part(block, "matches", DIALOG) ? nameOf(block) : "";
      const text = headingIn(block, el);
      return text || dialog ? hint(dialog + "|" + text) : NONE;
    }
    function before(a, b) {
      // Compare them in the closest tree that holds both.
      const line = (e) => {
        const all = [];
        for (; e; e = up(e)) all.unshift(e);
        return all;
      };
      const [x, y] = [line(a), line(b)];
      let i = 0;
      while (x[i] && x[i] === y[i]) i++;
      if (!i || !x[i] || !y[i]) return false;
      for (let e = x[i]; e; e = part(e, "nextElementSibling")) if (e === y[i]) return true;
      // A shadow tree comes before what its host holds itself.
      return !!part(x[i], "getRootNode")?.host && !part(x[i], "parentElement") &&
        !!part(y[i], "parentElement");
    }

    // Pages inside a frame have no address that the app knows of.
    const place = top || guidePort !== undefined
      ? NONE
      : hint(address(doc.URL).split("|").slice(0, 3).join("|"));
    const PLENTY = 24;
    // Two lines of text or a small card. Anything longer is a page.
    const CARD = 1000;
    const overlay = (el) =>
      part(el, "matches", DIALOG) ||
      /^(?:fixed|sticky)$/.test(view.getComputedStyle(el).position ?? "");
    // A button answers for everything that was filled in with it, and so does
    // Enter in one of the fields. Each engine can have other fields that
    // don't show, so those don't make a form.
    function filled(el) {
      const item = switched(el);
      let box = item.form ?? closest(item, "form");
      if (!box && presses(el)) {
        const fields = everything(
          (e) =>
            e !== item &&
            part(e, "matches", FIELDS) &&
            e.type !== "hidden" &&
            visible(e),
        );
        box = up(item);
        while (box && !part(box, "matches", PAGE_WIDE) && !fields.some((e) => holds(box, e)))
          box = up(box);
        if (box && part(box, "matches", PAGE_WIDE)) box = null;
      }
      return box && (presses(el) || typed(item)) ? content(box, el).values : NONE;
    }

    // Around the page itself, or around all that is in it.
    const wider = (box) =>
      part(box, "matches", PAGE_WIDE) || !!part(box, "querySelector", PAGE_WIDE);

    // The leading page chooses how much around a control counts. That is the
    // whole item if the control repeats, and otherwise the closest block that
    // says something.
    function contextOf(el, keys) {
      const beside = (other) => !holds(other, el) && !holds(el, other) && visible(other);
      const others = alike(keys).filter(beside);
      // Another "Open" a row further on ends this row, wherever that one leads.
      const akin = blank(keys[LABEL]) ? others : alike(keys, true).filter(beside);
      const apart = (block) => !akin.some((other) => holds(block, other));
      const consent = purpose === "Press" ? aboutConsent(el) : null;
      let levels = 0;
      let around = content(el, el);
      let item = null;
      if (akin.length) {
        let card = el;
        for (let next = up(card); next && levels < 64 && apart(next); next = up(card)) {
          card = next;
          levels++;
        }
        const whole = content(card, el);
        if (whole.size <= 2000) {
          item = card;
          around = whole;
        } else levels = 0;
      }
      const same = (a, b) =>
        ["text", "pictures", "values"].every((key) => equal(a[key], b[key]));
      const peer = (other) => {
        const block = climb(other, levels);
        return !block || same(content(block, other), around);
      };
      if (!item) {
        // All of a dialog counts, and all of a card. Nothing marks a card, so
        // go on for as long as what is around it still reads like one.
        // A cookie dialog is compared as a whole below.
        const box = closest(el, DIALOG);
        const inBox = (block) => box && block !== box && holds(box, block);
        for (let next = up(el), at = el; next && levels < 64 && apart(next); next = up(next)) {
          // The rest of the page has nothing to do with it any more.
          if (around.amount && wider(next)) break;
          const more = content(next, el);
          const enough =
            around.amount >= PLENTY || (around.amount && at !== el && overlay(at));
          const ends = consent || (more.size > CARD && !inBox(at));
          if (enough && ends && !others.some(peer)) break;
          at = next;
          levels++;
          around = more;
        }
      }
      const twin = others.some(peer);
      // Look for a heading in there first, and then further out.
      let scope = 0;
      let title = NONE;
      for (let box = el; box && scope < 64; box = up(box)) {
        title = titleIn(box, el);
        if (!blank(title)) break;
        const next = up(box);
        if (!next || (overlay(box) && content(box, el).amount)) break;
        scope++;
      }
      const { text, pictures, values } = around;
      return {
        twin,
        context: {
          up: levels,
          text,
          pictures,
          values,
          form: entered(el, consent),
          chosen: behind(el, consent),
          scope,
          title,
          place,
        },
      };
    }
    // The same surroundings, or none at all if they can't be read.
    function surrounded(el, want, consent) {
      const block = climb(el, want.up);
      const scope = climb(el, want.scope);
      if (!block || !scope) return false;
      const here = content(block, el);
      const loading = blank(here.pictures) || blank(want.pictures);
      return (
        equal(here.text, want.text) &&
        equal(here.values, want.values) &&
        equal(entered(el, consent), want.form) &&
        // A cookie choice is the same one whatever is selected behind it.
        equal(behind(el, consent), want.chosen) &&
        // A picture without an address says nothing yet. Enough text does.
        (loading ? here.amount >= PLENTY : equal(here.pictures, want.pictures)) &&
        equal(titleIn(scope, el), want.title) &&
        (consent || equal(place, want.place))
      );
    }
    // Exactly one control may be left. Two that can't be told apart are as
    // good as none, wherever they are on the page and whatever their ids.
    function search(want, usable) {
      // Without a word about what is around it, nobody knows what it is for.
      if (!want.context && purpose === "Press") return null;
      let found = alike(want.keys).filter(usable);
      if (want.context) {
        const consent = !!(want.flags & FLAG.consent);
        found = found.filter((el) =>
          surrounded(el, want.context, consent && aboutConsent(el)),
        );
      }
      return found.length === 1 ? found[0] : null;
    }

    // Nothing but a choice about cookies, such as "Accept all" or "Alleen
    // noodzakelijke cookies". One other word can make it do something else.
    // A price is the other thing.
    const PRICE =
      /[$%\u00a2-\u00a5\u058f\u060b\u066a\u07fe\u07ff\u09f2\u09f3\u09fb\u0af1\u0bf9\u0e3f\u17db\u2030\u20a0-\u20cf\ua838\ufdfc\ufe69\ufe6a\uff04\uff05\uffe0\uffe1\uffe5\uffe6]/;
    function choice(text) {
      if (PRICE.test(text)) return false;
      const words = wordsOf(text, 1000);
      const among = (name) => (word) => list(name).includes(word);
      return (
        words.some(among("consent_words")) &&
        words.every((word) => among("consent_words")(word) || among("consent_fillers")(word))
      );
    }
    // Where such a choice counts, as the box around it: a page or a frame that
    // a consent platform serves, its window with one of its own buttons, or a
    // dialog whose title is about the cookies of this site, and nothing else.
    // Only the innermost dialog with a title counts. What a dialog says further
    // on decides nothing. Neither does a name on something around the
    // whole page, or a name that anyone could give to anything.
    function consentBox(el) {
      if (guidePort !== undefined) return null;
      const { hostname, search } = new URL(doc.URL);
      if (fits("consent_hosts", hostname)) return closest(el, DIALOG) ?? body;
      const named = [...new URLSearchParams(search).keys()];
      const message = !top && named.some((name) => fits("consent_queries", name));
      const windows = mellowWords.consent_platforms
        .concat(message ? mellowWords.consent_messages : [])
        .map((line) => line.split(" => "));
      let titled = false;
      for (let e = el; e && !wider(e); e = up(e)) {
        for (const [box, button] of windows) {
          if (!part(e, "matches", box)) continue;
          const own = closest(el, button);
          if (own && own !== e && holds(e, own)) return e;
        }
        if (titled || !part(e, "matches", DIALOG)) continue;
        const heading = [...e.querySelectorAll(HEADING)].find(visible);
        const names = [nameOf(e), tidy(heading?.textContent ?? "")].filter(Boolean);
        titled = names.length > 0;
        if (
          titled &&
          says(["consent_titles"], names[0]) &&
          !names.some((name) => says([...RISKS, "consent_refusals"], name))
        )
          return e;
      }
      return null;
    }
    // Dialogs about cookies open at their own pace in each engine. The app
    // may wait longer for one of these than for an ordinary button.
    const aboutConsent = (el) =>
      presses(el) && choice(labelOf(el)) && (!shown(el) || choice(shown(el)))
        ? consentBox(el)
        : null;
    // "Save my choices" stands for the switches above it, and some of those
    // only show in their class how they stand. "Accept all" doesn't look at
    // them.
    const SWITCHES =
      "input[type=checkbox],input[type=radio],[role=switch],[role=checkbox],[role=radio],[class*=toggle],[class*=switch],[class*=checkbox]";
    const saves = (el) => wordsOf(labelOf(el)).some((word) => list("consent_saves").includes(word));
    function switches(box) {
      const all = everything((e) => part(e, "matches", SWITCHES));
      if (all.cut) return unlike();
      return (
        all
          .filter((e) => holds(box, e))
          .map((e) =>
            [
              e.localName === "input" ? e.checked : part(e, "getAttribute", "aria-checked"),
              ...(part(e, "getAttribute", "class") ?? "").split(/\s+/).filter(Boolean).sort(),
            ].join(" "),
          )
          .join("\n")
      );
    }
    // The dialog as a whole counts too, without how its switches stand. Parts
    // of it can still be loading, and then the app asks again. Only a dialog
    // too long to read, with every partner in it, goes without.
    function settled(el, box) {
      const all = content(box, el, true);
      const text = all.size > 20000 ? "" : all.text.join();
      return hint(text + (saves(el) ? "\n" + switches(box) : ""));
    }
    const behind = (el, consent) => (consent ? settled(el, consent) : chosen(el));
    const entered = (el, consent) => (consent && !saves(el) ? NONE : filled(el));
    // What it says on the button, whatever its label says.
    const shown = (el) => (typed(el) ? "" : part(el, "textContent")?.trim() || "");

    function namesOf(el) {
      const root = part(el, "getRootNode");
      const refs = (el.getAttribute("aria-labelledby") || "").split(/\s+/);
      return [
        ...["name", "aria-label", "placeholder", "title"].map((name) =>
          el.getAttribute(name),
        ),
        ...[...(el.labels ?? [])].map((label) => label.textContent),
        ...refs.map((ref) => ref && root?.getElementById?.(ref)?.textContent),
      ].filter(Boolean);
    }
    // Passwords, one-time codes and card details stay where they are typed.
    // These lists catch what people call them. They are not the safeguard: a
    // field that isn't known to be harmless counts as private too.
    function sensitive(name) {
      const squeezed = plain(name);
      if (list("private_parts").some((part) => squeezed.includes(part))) return true;
      const words = wordsOf(name);
      if (words.some((word) => list("private_words").includes(word))) return true;
      // "userpass", but not "compass".
      if (words.some((word) => /pass$/.test(word) && !/^(?:com|by|tres|over|under|sur)pass$/.test(word)))
        return true;
      // A code is private unless it is known to be about something else.
      const harmless = list("harmless_codes");
      const code = words.map(
        (word) => list("code_words").find((end) => word.endsWith(end) || word === end + "s"),
      );
      return words.some(
        (word, i) =>
          code[i] &&
          !harmless.includes(word.slice(0, word.lastIndexOf(code[i]))) &&
          !words.some((other) => harmless.includes(other)),
      );
    }
    const completes = (el) =>
      (el.getAttribute("autocomplete") || "").toLowerCase().split(/\s+/).filter(Boolean);
    const typed = (el) => editable(el) || el.localName === "select";
    function secret(el) {
      if (!el || el.nodeType === 9) return false;
      if (memory.passwords.has(el)) return true;
      if (el.localName === "input" && /^(?:password|file)$/.test(el.type))
        return true;
      if (completes(el).some((word) => fits("private_completes", word))) return true;
      if (!typed(el)) return false;
      // One box per digit of a code.
      if (el.maxLength === 1) return true;
      const style = view.getComputedStyle(el);
      if (style.webkitTextSecurity && style.webkitTextSecurity !== "none")
        return true;
      return sensitive(part(el, "id") || "") || namesOf(el).some(sensitive);
    }
    // Only a field that is known to be harmless is shared, by its type or by
    // one of its names. An unknown word, a name made by a framework or an id
    // says nothing. What can be chosen from a list is on the page already, so
    // there any word will do, as long as it isn't just a month or a number.
    function ordinary(el) {
      if (!el || secret(el)) return false;
      if (!typed(el))
        return el.localName === "input" && !/^(?:image|submit|button|reset)$/.test(el.type);
      if (el.localName === "select")
        return namesOf(el).some((name) =>
          wordsOf(name).some((word) => word.length > 2 && !list("empty_words").includes(word)),
        );
      if (el.localName === "input" && /^(?:search|email|url|date|week|time|datetime-local)$/.test(el.type))
        return true;
      if (el.getAttribute("role") === "searchbox") return true;
      if (completes(el).some((word) => fits("known_completes", word))) return true;
      if (/^[qsk]$/i.test(el.getAttribute("name") ?? "")) return true;
      return namesOf(el).some((name) => {
        const words = wordsOf(name);
        const known = (word) => list("known_words").includes(word);
        return (
          words.some((word) => list("strong_words").includes(word)) ||
          (words.some(known) &&
            words.every((word) => known(word) || list("empty_words").includes(word)))
        );
      });
    }
    // A component that shows nothing of what it holds. There could be a
    // password in it.
    const opaque = (el) =>
      !!el && /-/.test(part(el, "localName") ?? "") && !shadow(el) && !editable(el);
    // Focus can't rest on a plain element. Something closed inside it has it.
    const veiled = (el) =>
      !frames(el) &&
      (opaque(el) ||
        (!typed(el) && !part(el, "matches", SOLID + "," + LOOSE) && !scrolls(el)));
    const BUTTON =
      "button,summary,input[type=submit],input[type=image],input[type=button],[role=button]";
    const submits = (el) =>
      (el.localName === "button" && !!el.form && el.type === "submit") ||
      (el.localName === "input" && /^(?:submit|image)$/.test(el.type));
    const TOGGLES = "[role=checkbox],[role=radio],[role=switch],[role=slider]";
    // Something a person presses, seen from whatever they hit inside it. A
    // link without an address is a button too, or one that stays on the page,
    // and so is a label for one.
    function presses(el) {
      const item = switched(el);
      if (closest(item, BUTTON)) return true;
      const link = closest(item, "a,area,[role=link]");
      if (link) {
        // A script of the page sends this one as a form.
        if (["data-method", "data-turbo-method"].some((name) => link.hasAttribute(name)))
          return true;
        const to = destination(link);
        const page = (url) => address(url).split("|").slice(0, 3).join("|");
        return !to || page(link.getAttribute("href") ?? "") === page(doc.URL);
      }
      if (closest(item, FIELDS + "," + TOGGLES)) return false;
      return (
        !!closest(item, SOLID + "," + LOOSE) ||
        view.getComputedStyle(item).cursor === "pointer"
      );
    }
    // One pane holds the password. Sending the other panes' copies of that
    // form would only submit an incomplete sign-in or payment. So a button
    // waits for the user unless what is around it is known to be harmless.
    const PAGE_WIDE = "html,body,main,[role=main]";
    const BARS =
      "header,nav,footer,[role=banner],[role=navigation],[role=contentinfo]";
    const LANDMARK = PAGE_WIDE + "," + BARS;
    const RISKS = ["sign_in", "pay", "order", "confirm"];
    function risky(el, acts) {
      const said = [labelOf(el), shown(el)];
      // Nobody reads that much on a button, and not all of it was looked at.
      return risks(...said) || (acts && said.some((text) => text.length > 120));
    }
    const risks = (...texts) => texts.some((text) => says(RISKS, text));
    // "/orders/1/pay" and "/checkout", but not a headline with such a word.
    const buys = (link) =>
      (address(link.getAttribute("href") ?? "").split("|")[1] ?? "")
        .split("/")
        .some((part) => {
          const words = wordsOf(part).join(" ");
          return ["pay", "order"].some((name) =>
            list(name).some((item) => item.replace("=", "") === words),
          );
        });
    // What a page in a frame could ask for. Its own page can't tell.
    function frameRisk(el) {
      if (!visible(el)) return null;
      const src = el.getAttribute("src") || el.getAttribute("data") || "";
      let inner;
      try {
        inner = el.contentDocument;
      } catch {
        inner = null;
      }
      const [home, , query] = address(src).split("|");
      const foreign = inner === null || (/^https?:/.test(home) && home !== String(view.origin));
      const names = [src.split(/[?#]/)[0], ...["title", "name", "id", "aria-label"].map((n) => el.getAttribute(n))]
        .filter(Boolean)
        .join(" ");
      const asks =
        list("paying_parts").some((part) => plain(names).includes(part)) ||
        wordsOf(names).some(
          (word) => /^pay|pay$/.test(word) || list("paying_words").includes(word.replace(/s$/, "")),
        );
      const consent =
        fits("consent_hosts", home.replace(/^https?:\/\//, "")) ||
        (/^sp_message_iframe_\d+$/.test(part(el, "id")) &&
          (query ?? "").split("&").some((item) => fits("consent_queries", item.split("=")[0])));
      if (asks && !consent) return "asks";
      if (!foreign)
        return inner?.querySelector?.("input[type=password],[autocomplete^=cc-]")
          ? "asks"
          : null;
      // As low as a field, and not one of the usual sizes of an advertisement.
      const { width, height } = part(el, "getBoundingClientRect");
      const ad = [[320, 50], [320, 100], [300, 50], [468, 60], [728, 90], [970, 90]]
        .some(([w, h]) => Math.abs(width - w) < 2 && Math.abs(height - h) < 2);
      return height <= 130 && width >= 60 && !ad ? "field" : "foreign";
    }
    function guarded(el) {
      const item = switched(el);
      const acts = presses(el);
      const consent = aboutConsent(item);
      const link = acts ? null : closest(item, "a[href],area[href],[role=link]");
      if (!consent && (acts || link) && risky(item, acts)) return true;
      if (link && buys(link)) return true;
      // A bare "Yes" or "Continue" does what the heading above it says, or the
      // name of its dialog.
      if (acts && !consent) {
        const about = [headingIn(page("documentElement"), item)];
        for (let e = item; e; e = up(e)) if (part(e, "matches", DIALOG)) about.push(nameOf(e));
        if (risks(...about)) return true;
      }
      // A link that only loads a page sends nothing from the fields around it.
      if (link && purpose === "Press") return false;
      const fields = [], framed = [], titles = [];
      const all = everything(
        (e) =>
          part(e, "matches", [FIELDS, FRAMES, BUTTON, HEADING, LANDMARK].join()) ||
          /-/.test(part(e, "localName")) ||
          memory.passwords.has(e),
      );
      if (all.cut) return true;
      const marks = all.filter((e) => part(e, "matches", LANDMARK));
      for (const e of all) {
        const closed = memory.passwords.has(e) || (opaque(e) && vault(e));
        if (closed || editable(e) || (part(e, "matches", FIELDS) && secret(e))) {
          if (e.type !== "hidden") fields.push([e, closed || secret(e)]);
        } else if (part(e, "matches", FRAMES)) {
          const risk = frameRisk(e);
          if (risk) framed.push([e, risk]);
        } else if (part(e, "matches", BUTTON + "," + HEADING)) titles.push(e);
      }
      const around = (e) => e.form || closest(e, "form");
      const form = around(item);
      const holdsField = (box) =>
        fields.some(([e, hidden]) => e !== item && (hidden || visible(e)) && holds(box, e));
      const wide = (box) => {
        if (part(box, "matches", PAGE_WIDE)) return true;
        const size = part(box, "getBoundingClientRect");
        return (
          marks.some((mark) => mark !== box && holds(box, mark)) ||
          (size.width >= view.innerWidth * 0.9 && size.height >= view.innerHeight)
        );
      };
      // The form, or else the smallest box with something to fill in.
      let group = form;
      if (!form || !fields.some(([e]) => around(e) === form))
        for (group = up(form ?? item); group; group = up(group)) {
          if (wide(group)) {
            group = null;
            break;
          }
          if (holdsField(group) || framed.some(([e]) => holds(group, e))) break;
        }
      const within = (e) => (group && holds(group, e)) || (form && around(e) === form);
      if (fields.some(([e, hidden]) => hidden && within(e))) return true;
      if (framed.some(([e]) => within(e))) return true;
      // A bar with a search field often has a link to sign in as well.
      const bar = group && part(group, "matches", BARS);
      if (!consent && group && !bar && titles.some((e) => within(e) && risks(labelOf(e), shown(e)))) return true;
      if (consent) return false;
      // Nothing smaller than the page. Anything private that shows counts.
      if (framed.some(([, risk]) => risk === "asks")) return true;
      return (
        !group &&
        (fields.some(([e, hidden]) => hidden && visible(e)) ||
          framed.some(([, risk]) => risk === "field"))
      );
    }
    // A closed component the size of a field, with nothing in it to read.
    function vault(el) {
      const box = part(el, "getBoundingClientRect");
      return (
        box.width >= 80 &&
        box.height >= 16 &&
        box.height <= 200 &&
        !part(el, "textContent")?.trim() &&
        !part(el, "childElementCount")
      );
    }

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
      // What the body says about scrolling is for the whole page, unless the
      // element around it has something to say itself.
      const html = el === body && part(el, "parentElement");
      if (html && /^(?:visible)?$/.test(view.getComputedStyle(html).overflowY ?? "")) return false;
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
      let active = page("activeElement") || body;
      for (let depth = 0; depth < 16; depth++) {
        const inner = active && shadow(active)?.activeElement;
        if (!inner) break;
        active = inner;
      }
      return active;
    }
    const idle = (el) => !el || el === body || el === page("documentElement");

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
      // The caller looks up which document this element holds. It doesn't
      // take anyone's word for that.
      if (!memory.frames) return fail("Page");
      memory.frame = frame;
      return {
        id,
        frame: { id: 0 },
        area: extentOf(inner),
        at: {
          x: fraction((p.x - inner.left) / inner.width),
          y: fraction((p.y - inner.top) / inner.height),
        },
        target: report(frame, p, box),
      };
    }

    const FLAG = {
      secret: 1,
      guard: 2,
      consent: 4,
      select: 8,
      labelled: 16,
      acts: 32,
      twin: 64,
      still: 128,
      ordinary: 256,
      unknown: 512,
      glides: 1024,
      rests: 2048,
    };
    // Text or empty space, where a click does nothing by itself.
    const still = (el) =>
      !frames(el) &&
      !closest(el, SOLID + "," + LOOSE) &&
      view.getComputedStyle(el).cursor !== "pointer";
    function report(el, p, box) {
      const keys = describe(el);
      const press = purpose === "Press";
      const target = {
        origin,
        keys,
        spot: fractions(p),
        within: {
          x: fraction((p.x - box.left) / (box.width || 1)),
          y: fraction((p.y - box.top) / (box.height || 1)),
        },
        state: scrolling ? NONE : stateOf(el),
        flags: 0,
        offset: 0,
      };
      if (scrolling) return target;
      let flags = 0;
      if (keyboard && !idle(el) && veiled(el)) memory.passwords.add(el);
      const item = switched(el);
      if (secret(item)) flags |= FLAG.secret;
      else if (ordinary(item)) flags |= FLAG.ordinary;
      else if (typed(item)) flags |= FLAG.unknown;
      const acts = presses(el);
      if (acts) flags |= FLAG.acts;
      const leads = closest(item, "a[href],area[href],[role=link]");
      if ((press || keyboard) && (acts || leads || keyboard) && guarded(el))
        flags |= FLAG.guard;
      if (press && aboutConsent(el)) flags |= FLAG.consent;
      if (switched(el).localName === "select") flags |= FLAG.select;
      if (!nameless(keys)) flags |= FLAG.labelled;
      if (press && still(el)) flags |= FLAG.still;
      if (!expected && purpose !== "Hover" && !idle(el)) {
        // Every key asks about the same field again.
        const before = memory.named;
        // Suggestions can open below it in the meantime. A new heading is
        // another step of the page.
        const same =
          keyboard &&
          before?.el === el &&
          before.keys.every((key, i) => equal(key, keys[i])) &&
          equal(titleIn(climb(el, before.found.context.scope), el), before.found.context.title);
        const around = same
          ? { ...before.found, context: { ...before.found.context, form: filled(el) } }
          : contextOf(el, keys);
        if (keyboard) memory.named = { el, keys, found: around };
        target.context = around.context;
        if (around.twin) flags |= FLAG.twin;
        if (item.localName === "select") memory.picked = el;
      }
      return { ...target, flags };
    }
    // A picture can stick out of the link around it, and a switch out of its
    // label. A click there is a click on the whole.
    function reach(el, p, box) {
      const leaf = purpose === "Press" && leafAt(p);
      if (!leaf || leaf === el || !holds(el, leaf)) return box;
      const part = leaf.getBoundingClientRect();
      const left = Math.min(box.left, part.left);
      const top = Math.min(box.top, part.top);
      return {
        left,
        top,
        width: Math.max(box.left + box.width, part.left + part.width) - left,
        height: Math.max(box.top + box.height, part.top + part.height) - top,
      };
    }
    const found = (el, p, box, extra) => ({
      id,
      result: {
        Ok: {
          at: fractions(p),
          area: extentOf(reach(el, p, box)),
          target: { ...report(el, p, box), ...extra },
          page: memory.page,
          beat: memory.beat,
        },
      },
    });

    function takes(el, leaf) {
      const mine = control(leaf);
      return (
        mine === el || mine === switched(el) || (holds(el, leaf) && still(el) && still(leaf))
      );
    }
    // Aim at the same part of a control. A link that wraps over two lines
    // has corners that belong to other text. Try its middle and its lines
    // before giving up, and bring it into view once if it is below the fold.
    function aim(el, within, reveal) {
      // Another control can lie inside this one, such as a checkbox in a
      // block of text. That one has a meaning of its own.
      const owns = (p) => {
        const leaf = leafAt(p);
        return !!leaf && (scrolling ? holds(el, leaf) : takes(el, leaf));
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

    // From here on only this element takes the press that comes next. In the
    // page around a frame that is the frame itself, which gets no event here.
    // The app sends the press within seconds, or not at all.
    function arm(p, el, owns, stays = true) {
      const says = () => labelOf(el) + "\n" + shown(el);
      const said = says();
      const takes = (event, reads) => {
        const hit = event.composedPath?.()[0];
        const leaf = !hit || shadow(hit) ? leafAt({ x: event.clientX, y: event.clientY }) : hit;
        return !!leaf && owns(leaf) && (!reads || says() === said);
      };
      memory.landed = undefined;
      memory.held = null;
      const now = view.performance?.now() ?? 0;
      memory.armed = { p, takes, gone: () => !visible(el), at: now, stays, lasts: stays ? 5000 : 1500 };
    }
    if (purpose === "Cover") {
      // Something else can lie over a frame, and would get its click.
      const p = point(at);
      const leaf = leafAt(p);
      if (!frames(leaf)) return fail("Layout");
      arm(p, leaf, (other) => other === leaf, false);
      return into(leaf, p);
    }
    // A question about the leading page means that the next press is the
    // user's own.
    if (!expected) memory.armed = memory.held = null;
    if (sampling) return sample();
    if (keyboard) return focusSame();
    if (choosing) return choose();
    if (align) return lineUp();
    return expected ? follow() : lead();

    // The pane in front. Describe what is under the pointer, nothing more.
    function lead() {
      const p = point(at);
      const leaf = leafAt(p);
      // A scrollbar or an empty edge. The click still goes to this pane, and
      // only this answer says that it meant nothing on the page.
      if (!leaf) return fail("Layout");
      if (frames(leaf)) return into(leaf, p);
      if (scrolling) {
        const scroller = region(leaf);
        if (pan && (!canPan(leaf, scroller) || !extent(scroller)))
          return fail("Control");
        return found(scroller, p, boxOf(scroller), {
          offset: positionOf(scroller),
        });
      }
      const el = control(leaf);
      const box = part(el, "getBoundingClientRect");
      if (!(box.width > 0 && box.height > 0)) return fail("Control");
      // Nobody can say what a click does inside such a component.
      if (opaque(el) && !labelOf(el)) return fail("Control");
      return found(el, p, box);
    }

    // Another pane. Find the same control, then a point that really hits it.
    function follow() {
      const press = purpose === "Press";
      const near = leafAt(point(expected.spot));
      if (purpose === "Frame") {
        const frame = search(expected, (el) => frames(el) && visible(el));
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
          scroller = listLike(expected);
        if (!scroller) return fail("Control");
        if (pan && !extent(scroller)) return fail("Control");
        const spot = aim(scroller, expected.within, false);
        if (!spot) return fail("Layout");
        if (pan && !canPan(leafAt(spot.p), scroller)) return fail("Control");
        // A wheel over a field that has focus can change what is in it.
        if (!align && turns(leafAt(spot.p))) return fail("Sensitive");
        return found(scroller, spot.p, spot.box, {
          offset: positionOf(scroller),
        });
      }
      // Pointing does no harm, so the nearest match will do for that. A
      // click needs the only one.
      const close = near && !frames(near) ? control(near) : null;
      const el =
        !press && close && strict(describe(close), expected.keys)
          ? close
          : search(expected, visible);
      if (!el) return fail("Control");
      if (press && still(el) !== !!(expected.flags & FLAG.still))
        return fail("Control");
      const spot = aim(el, expected.within, press);
      if (!spot) return fail("Layout");
      if (press && disabled(el)) return fail("Control");
      if (press) arm(spot.p, el, (leaf) => takes(el, leaf));
      return found(el, spot.p, spot.box);
    }
    function turns(leaf) {
      const active = activeField();
      return (
        part(active, "matches", "select,input[type=number],input[type=range],[role=spinbutton],[role=slider]") &&
        holds(active, leaf)
      );
    }
    function listLike(want) {
      const all = everything((el) => el !== root && scrolls(el))
        .concat(root)
        .map((el) => [score(describe(el), want.keys), el])
        .filter(([total]) => total >= ENOUGH)
        .sort(([a], [b]) => b - a);
      return all.length && (all.length < 2 || all[0][0] > all[1][0]) ? all[0][1] : null;
    }

    // Ladybird's helper does this part by itself.
    // Keys go to the focused element. Put focus on the same field first.
    function focusSame() {
      let active = activeField();
      if (!expected) {
        if (frames(active)) {
          const box = active.getBoundingClientRect();
          return into(active, {
            x: box.left + box.width / 2,
            y: box.top + box.height / 2,
          });
        }
        if (idle(active)) active = body || page("documentElement");
      } else if (expected.keys.every(blank)) {
        // Nothing has focus in the leading pane. Leave a field here alone
        // rather than type a shortcut into it.
        if (!idle(active)) active.blur?.();
        active = body || page("documentElement");
      } else {
        // The next key for a field that was looked up just before.
        const wanted = JSON.stringify([expected.keys, expected.context]);
        const known =
          !idle(active) &&
          memory.field?.el === active &&
          memory.field.wanted === wanted &&
          strict(describe(active), expected.keys) &&
          (!expected.context ||
            (equal(filled(active), expected.context.form) &&
              equal(
                titleIn(climb(active, expected.context.scope), active),
                expected.context.title,
              )));
        const el = known ? active : search(expected, visible);
        if (!el) return fail("Control");
        memory.field = { el, wanted };
        if (secret(el) || (typed(el) && !ordinary(el))) return fail("Sensitive");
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
      const box = part(active, "getBoundingClientRect");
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
      // The leading page asks about the list that was opened there, whatever
      // changed around it since.
      const mine = purpose === "Choice" && memory.picked;
      const el =
        mine && mine.isConnected !== false && equal(describe(mine)[KIND], expected.keys[KIND])
          ? mine
          : search(expected, () => true);
      if (!el || !ordinary(switched(el))) return fail("Control");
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

    // So far that part.
    // Not every engine tells a page when an animation is over. So see if it is
    // still at the same place a few frames later.
    function rests(scroller) {
      memory.places ??= new WeakMap();
      const now = view.performance?.now() ?? 0;
      const was = memory.places.get(scroller);
      const at = scroller[pos];
      const glides = memory.glide && now - memory.glide.seen < 250;
      const same = !glides && was && was.pos === pos && Math.abs(was.at - at) < 0.5;
      if (!same) memory.places.set(scroller, { pos, at, since: now });
      return !!same && now - was.since >= 50;
    }

    // Smooth scrolling in an engine starts over with each new place, from where
    // the page was a moment ago, and so steps back. This only ever comes closer.
    function glideTo(scroller, goal, start) {
      const now = () => view.performance?.now() ?? 0;
      const go = (to) => scroller.scrollTo({ [start]: to, behavior: "instant" });
      const calm = view.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
      const last = memory.glide;
      const runs = last?.scroller === scroller && last.pos === pos && now() - last.seen < 250;
      if (runs) return void (last.goal = goal);
      memory.glide = null;
      if (!view.requestAnimationFrame || calm) return go(goal);
      const mine = (memory.glide = { scroller, pos, goal, at: scroller[pos], seen: now(), last: 0 });
      const step = () => {
        if (memory.glide !== mine) return;
        const was = scroller[pos];
        const left = mine.goal - was;
        // The user or the page moves it somewhere else.
        if (Math.abs(was - mine.at) > 2) return void (memory.glide = null);
        // A busy machine draws few frames. It takes as long there, in larger steps.
        const time = Math.min(150, now() - mine.seen);
        // It sets off slowly and gets there slowly.
        const most = ((8 + 1.6 * mine.last) * time) / 16;
        const part = Math.max(Math.min(Math.abs(left) * (1 - Math.exp(-time / 60)), most), 1);
        mine.last = (part * 16) / Math.max(time, 1);
        const done = Math.abs(left) <= 1;
        go(done ? mine.goal : was + Math.sign(left) * part);
        if (done) return void (memory.glide = null);
        mine.at = scroller[pos];
        mine.seen = now();
        view.requestAnimationFrame(step);
      };
      view.requestAnimationFrame(step);
    }

    // On a settled scroll, keep the same part of a named item in view.
    // Send only a checksum and two fractions. Never use a peer's name as
    // a selector, a click target or the identity of the scroll container.
    function lineUp() {
      let scroller;
      if (expected) scroller = listLike(expected);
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
      const way = expected?.flags ?? 0;
      if (way & FLAG.rests && !rests(scroller)) return fail("Interrupted");
      function anchorKey(el) {
        const test = testOf(el);
        const name = test || el.id;
        if (!name || name.length > 128) return null;
        return fingerprint(JSON.stringify([el.localName, !!test, name]));
      }
      function uniqueItem(key) {
        // Only scan small trees, even if a page has a million descendants.
        const walker = page("createTreeWalker", scroller, 1);
        if (!walker) return null;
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
          // A jump of a few lines looks like a hiccup. One of a whole page is
          // what the leading page did as well.
          const near = Math.abs(scroller[pos] - goal) < box[size];
          if (way & FLAG.glides && near) glideTo(scroller, goal, start);
          else scroller.scrollTo({ [start]: goal, behavior: "instant" });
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
      // This is one fixed, public text. It only goes into an empty field, so
      // what the other fields hold doesn't matter.
      if (expected && !inserting) el = search({ ...expected, context: null }, visible);
      else el = leafAt(p);
      if (!el) return fail(expected ? "Control" : "Layout");
      if (!emptyField(el)) return fail("Sensitive");
      const spot = inserting
        ? { p, box: el.getBoundingClientRect() }
        : aim(el, expected?.within ?? { x: 32768, y: 32768 }, false);
      if (!spot) return fail("Layout");
      if (!expected) spot.p = p;
      if (inserting) {
        if (!strict(describe(el), expected.keys)) return fail("Control");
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
        if (!strict(describe(el), expected.keys)) return fail("Control");
        el.setRangeText(example, 0, 0, "end");
        el.dispatchEvent(input);
        if (el.value !== example) return fail("Control");
      }
      return found(el, spot.p, spot.box);
    }
  } catch {
    return fail("Control");
  }
}
