// The questions of a linked comparison, answered inside the page's engine.
// The caller runs this where the page's own scripts can't reach it, asks one
// document at a time and passes the same `memory` for the life of that
// document. Keep the input numeric and the result free of page text, URLs
// and DOM references.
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
    // Every element that passes a cheap test, in the order of the page.
    function everything(wanted) {
      const found = [];
      const trees = [null];
      let budget = 60000;
      for (let i = 0; i < trees.length && i < 256; i++) {
        const all = trees[i]
          ? trees[i].querySelectorAll("*")
          : page("querySelectorAll", "*");
        for (const el of all) {
          if (--budget < 0 || found.length >= 8192) return found;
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
    const DECORATION =
      /^(?:utm_.*|gclid|fbclid|msclkid|dclid|gbraid|wbraid|_ga|_gl|mc_eid)$/;
    function address(raw) {
      try {
        const url = new URL(raw, doc.baseURI || doc.URL);
        const query = url.search
          .slice(1)
          .split("&")
          .filter((item) => item && !DECORATION.test(item.split("=")[0]));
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
    function pathOf(el) {
      const parts = [];
      for (let e = el; e && parts.length < 160; ) {
        const id = part(e, "id");
        const name = part(e, "localName");
        if (e !== el && id) {
          parts.push("#", String(id).replace(/\d+/g, "#"));
          break;
        }
        let index = 0;
        for (
          let p = part(e, "previousElementSibling");
          p && index < 2048;
          p = part(p, "previousElementSibling")
        )
          if (part(p, "localName") === name) index++;
        parts.push(name, index);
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
    const wording = (el) =>
      hint(
        (part(el, "textContent") || "")
          .replace(/\s+/g, " ")
          .trim()
          .toLowerCase()
          .slice(0, 4000) || " ",
      );
    const climb = (el, levels) => {
      for (let i = 0; el && i < levels; i++) el = up(el);
      return el;
    };
    function alike(keys) {
      const kinds = new Map();
      return everything((el) => {
        const kind = kindOf(el);
        let fits = kinds.get(kind);
        if (fits === undefined) {
          fits = equal(hint(kind), keys[KIND]);
          kinds.set(kind, fits);
        }
        return fits;
      }).filter((el) => strict(describe(el), keys));
    }
    // A list repeats its buttons. What tells them apart is the text around
    // each: the largest part of the page that holds no second one. A button
    // that is alone can still belong to a row, so name that too.
    function rowOf(el, keys) {
      const others = alike(keys).filter((other) => other !== el && visible(other));
      if (others.length) {
        let card = el,
          levels = 0;
        for (let next = up(card); next && levels < 64; next = up(card)) {
          if (others.some((other) => holds(next, other))) break;
          card = next;
          levels++;
        }
        const key = wording(card);
        const twin = others.some((other) => {
          const peer = climb(other, levels);
          // An id can still tell two equal rows apart.
          const id = describe(other)[ID];
          return (
            (!peer || equal(wording(peer), key)) &&
            (blank(id) || blank(keys[ID]) || equal(id, keys[ID]))
          );
        });
        return { row: { up: levels, key }, twin };
      }
      for (let e = el, levels = 0; e && levels < 12; e = up(e), levels++)
        if (part(e, "matches", "li,tr,[role=row],[role=listitem]"))
          return (part(e, "textContent") || "").length <= 600
            ? { row: { up: levels, key: wording(e) }, twin: false }
            : null;
      return null;
    }
    // Exactly one control may be left. Two that can't be told apart are as
    // good as none, wherever they are on the page.
    function search(want, usable) {
      let found = alike(want.keys).filter(usable);
      if (want.row)
        found = found.filter((el) => {
          const row = climb(el, want.row.up);
          return row && equal(wording(row), want.row.key);
        });
      const has = (i) => !blank(want.keys[i]);
      const same = (el, i) => equal(describe(el)[i], want.keys[i]);
      // Without a name of its own, only the exact same place will do.
      if (nameless(want.keys) || (want.flags & FLAG.still && found.length > 1))
        found = found.filter((el) => same(el, PATH));
      for (const i of [ID, TEST, NAME])
        if (found.length > 1 && has(i)) {
          const named = found.filter((el) => same(el, i));
          if (named.length) found = named;
        }
      if (found.length !== 1) return null;
      // A field with another name is another field. Frames often get a random
      // one, and their address already had to match.
      const [el] = found;
      const field = part(el, "matches", FIELDS);
      const name = describe(el)[NAME];
      return field && has(NAME) && !blank(name) && !same(el, NAME) ? null : el;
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
        if (e === body) break;
        const className = part(e, "getAttribute", "class") || "";
        if (CONSENT.test(part(e, "id") + " " + className.slice(0, 200))) return true;
        if (
          part(e, "matches", "dialog,[role=dialog],[role=alertdialog]") &&
          CONSENT.test(labelOf(e))
        )
          return true;
      }
      return false;
    }

    // Passwords, one-time codes and card details stay where they are typed.
    // Read every name that a field has, in the languages people sign in with.
    const PASSWORD =
      /(?:^|user|login|new|old|current|confirm|repeat|your|account|my)pass(?:$|\d|word|code|phrase|wd|wort)|pass(?:word|code|phrase|wd|wort)|p(?:s)?wd|wachtwoord|kennwort|losenord|motdepasse|contrasen|(?:^|\W)senha|adgangskode|passord|salasana|heslo|jelszo|hasło|haslo|parola|парол|密码|密碼|パスワード|暗証番号|비밀번호/;
    const PAYMENT =
      /cardn|cardholder|ccnum|ccno|(?:credit|debit)card|kaartnummer|creditkaart|karten(?:nummer|prufnummer)|kreditkarte|numerode(?:la)?(?:carte|tarjeta)|numerod(?:ell)?acarta|numerodocartao|cartebancaire|tarjetade|cc(?:name|exp|csc)|cv[cv]2?(?:$|code)|csc$|expir(?:y|ation|es)|vervaldatum|gultigbis|ablaufdatum|mm\/?(?:yy|jj|aa)|prufziffer|cryptogramme|iban|(?:bank|account|routing|rekening|konto)(?:number|nummer)|burgerservicenummer|^bsn$|^ssn$|socialsecurity/;
    const ONETIME =
      /(?:security|verification|verify|confirmation|authentication|authenticator|auth|sms|onetime|access|beveiligings|verificatie|bevestigings|toegangs|sicherheits|bestatigungs|einmal)(?:code|password|passwort|kennwort)|codede(?:verification|securite|confirmation)|codigode(?:verificacion|seguridad)|codicedi(?:verifica|sicurezza)|onetime|(?:^|\W)t?otp(?:$|\W|code)|otp$|2fa|mfa|twofactor|^pin(?:code|number|nummer)?$|pincode/;
    const plain = (text) =>
      String(text)
        .slice(0, 200)
        .normalize("NFD")
        .replace(/[\u0300-\u036f]/g, "")
        .normalize("NFC")
        .toLowerCase()
        .replace(/[-_\s.:*()]+/g, "");
    function namesOf(el) {
      const root = part(el, "getRootNode");
      const refs = (el.getAttribute("aria-labelledby") || "").split(/\s+/);
      return [
        part(el, "id"),
        ...["name", "aria-label", "placeholder", "title"].map((name) =>
          el.getAttribute(name),
        ),
        ...[...(el.labels ?? [])].map((label) => label.textContent),
        ...refs.map((ref) => ref && root?.getElementById?.(ref)?.textContent),
      ].filter(Boolean);
    }
    function secret(el) {
      if (!el || el.nodeType === 9) return false;
      if (memory.passwords.has(el)) return true;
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
      // One box per digit of a code.
      if (el.maxLength === 1) return true;
      const style = view.getComputedStyle(el);
      if (style.webkitTextSecurity && style.webkitTextSecurity !== "none")
        return true;
      return namesOf(el)
        .map(plain)
        .some((name) => [PASSWORD, PAYMENT, ONETIME].some((set) => set.test(name)));
    }
    // A component that shows nothing of what it holds. There could be a
    // password in it.
    const opaque = (el) =>
      !!el && /-/.test(part(el, "localName") ?? "") && !shadow(el) && !editable(el);
    const BUTTON =
      "button,summary,input[type=submit],input[type=image],input[type=button],[role=button]";
    const submits = (el) =>
      (el.localName === "button" && !!el.form && el.type === "submit") ||
      (el.localName === "input" && /^(?:submit|image)$/.test(el.type));
    // Something a person presses, seen from whatever they hit inside it. A
    // link without an address is a button too, and so is a label for one.
    function presses(el) {
      const item = switched(el);
      if (closest(item, BUTTON)) return true;
      const link = closest(item, "a,area,[role=link]");
      if (link) return !destination(link);
      if (closest(item, FIELDS)) return false;
      return (
        !!closest(item, LOOSE) ||
        view.getComputedStyle(item).cursor === "pointer"
      );
    }
    // One pane holds the password. Sending the other panes' copies of that
    // form would only submit an incomplete sign-in or payment. Scripts can
    // submit a form from any button, and a sign-in doesn't need a form.
    function guarded(el) {
      const item = switched(el);
      const fields = everything((e) => part(e, "matches", FIELDS));
      const hidden = fields.filter(secret);
      if (!hidden.length) return false;
      const around = (e) => e.form || closest(e, "form");
      const form = around(item);
      if (form) return hidden.some((field) => around(field) === form);
      if (aboutConsent(item)) return false;
      for (let box = up(item); box && box !== body; box = up(box))
        if (fields.some((field) => holds(box, field)))
          return hidden.some((field) => holds(box, field));
      // The whole page is not a sign-in, unless it has nothing around it.
      return hidden.some((field) => up(field) === body);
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
      if (secret(switched(el)) || (keyboard && opaque(el))) flags |= FLAG.secret;
      const acts = presses(el);
      if (acts) flags |= FLAG.acts;
      if ((press || keyboard) && (acts || keyboard) && guarded(el))
        flags |= FLAG.guard;
      if (press && aboutConsent(el)) flags |= FLAG.consent;
      if (switched(el).localName === "select") flags |= FLAG.select;
      if (!nameless(keys)) flags |= FLAG.labelled;
      if (press && still(el)) flags |= FLAG.still;
      else if (!expected && purpose !== "Hover" && !idle(el)) {
        // Every key asks about the same field again.
        const before = memory.named;
        const row =
          before?.el === el && before.keys.every((key, i) => equal(key, keys[i]))
            ? before.row
            : rowOf(el, keys);
        if (keyboard) memory.named = { el, keys, row };
        if (row) target.row = row.row;
        if (row?.twin) flags |= FLAG.twin;
      }
      return { ...target, flags };
    }
    const found = (el, p, box, extra) => ({
      id,
      result: {
        Ok: {
          at: fractions(p),
          area: extentOf(box),
          target: { ...report(el, p, box), ...extra },
          page: memory.page,
          beat: memory.beat,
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

    if (purpose === "Cover") {
      // Something else can lie over a frame, and would get its click.
      const p = point(at);
      const leaf = leafAt(p);
      return frames(leaf) ? into(leaf, p) : fail("Layout");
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
      if (!(box.width > 0 && box.height > 0)) return fail("Layout");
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
      return found(el, spot.p, spot.box);
    }
    function listLike(want) {
      const all = everything((el) => el !== root && scrolls(el))
        .concat(root)
        .map((el) => [score(describe(el), want.keys), el])
        .filter(([total]) => total >= ENOUGH)
        .sort(([a], [b]) => b - a);
      return all.length && (all.length < 2 || all[0][0] > all[1][0]) ? all[0][1] : null;
    }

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
        const wanted = JSON.stringify([expected.keys, expected.row]);
        const known =
          !idle(active) &&
          memory.field?.el === active &&
          memory.field.wanted === wanted &&
          strict(describe(active), expected.keys);
        const el = known ? active : search(expected, visible);
        if (!el) return fail("Control");
        memory.field = { el, wanted };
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
    return fail("Layout");
  }
}
