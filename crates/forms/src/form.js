// Prepend compare/src/words.json as mellowWords. Keep one instance per live
// document in an isolated world. Never install it or a bridge in page script.
// scan() returns only {revision, overflow, forms} for the native adapter.
// Origins, document generations, policy, tickets and deadlines belong to it.
function mellowForms(doc) {
  "use strict";
  const ids = new WeakMap();
  let next = 1;
  function identity(node) {
    if (!ids.has(node)) ids.set(node, next++);
    return ids.get(node);
  }

  // Named elements can shadow members of document and form even in a
  // separate world. Use the original accessors for both.
  function getter(proto, key) {
    while (proto && !Object.hasOwn(proto, key)) proto = Object.getPrototypeOf(proto);
    return Object.getOwnPropertyDescriptor(proto, key).get;
  }
  const page = key => getter(Document.prototype, key).call(doc);
  const view = page("defaultView");
  const attr = (node, key) => Element.prototype.getAttribute.call(node, key);
  const tag = getter(Element.prototype, "localName");
  const shadow = getter(Element.prototype, "shadowRoot");
  const parent = getter(Node.prototype, "parentElement");
  const rootOf = node => Node.prototype.getRootNode.call(node);
  const walker = (root, mask) => Document.prototype.createTreeWalker.call(doc, root, mask);

  function active() {
    let node = page("activeElement");
    for (let depth = 0; node && depth < 16; depth++) {
      const inner = shadow.call(node)?.activeElement;
      if (!inner) return node;
      node = inner;
    }
    return null;
  }

  function editable(input) {
    if (!input.isConnected || input.ownerDocument !== doc ||
        input.disabled || input.readOnly || input.matches(":disabled")) return false;
    let node = input;
    for (let depth = 0; node; depth++) {
      if (depth >= 64 || attr(node, "hidden") !== null || attr(node, "inert") !== null ||
          attr(node, "aria-hidden") === "true" || attr(node, "aria-disabled") === "true")
        return false;
      const style = view.getComputedStyle(node);
      if (style.display === "none" || style.visibility !== "visible" ||
          Number(style.opacity) === 0 || style.contentVisibility === "hidden") return false;
      const root = rootOf(node);
      node = parent.call(node) ?? (root === doc ? null : root.host);
    }
    const box = input.getBoundingClientRect();
    const x = box.left + box.width / 2, y = box.top + box.height / 2;
    if (!(box.width > 1 && box.height > 1 && x >= 0 && x < view.innerWidth &&
          y >= 0 && y < view.innerHeight)) return false;
    let hit = Document.prototype.elementFromPoint.call(doc, x, y);
    for (let depth = 0; hit && hit !== input && depth < 16; depth++)
      hit = shadow.call(hit)?.elementFromPoint(x, y);
    return hit === input;
  }

  function textOf(label) {
    if (!label) return "";
    const nodes = walker(label, 5);
    let text = "";
    for (let i = 0; i < 16 && text.length < 256; i++) {
      const part = nodes.nextNode();
      if (!part) break;
      if (!(part instanceof Element)) text += " " + part.data.slice(0, 256);
    }
    return text;
  }

  const fold = text => text.replace(/(\p{Ll})(\p{Lu})/gu, "$1 $2")
    .toLowerCase().normalize("NFD").replace(/[\u0300-\u036f]/g, "").normalize("NFC");
  const terms = name => new Set(mellowWords[name].join("|").split("|"));
  const search = terms("strong_words");
  const harmless = terms("harmless_codes");
  const codes = terms("code_words");
  const sensitive = mellowWords.private_parts.slice(1, 3).join("|").split("|");

  function clues(input) {
    const parts = ["id", "name", "aria-label", "placeholder", "title"]
      .map(key => (attr(input, key) ?? "").slice(0, 256));
    for (let i = 0; i < Math.min(4, input.labels.length); i++)
      parts.push(textOf(input.labels[i]));
    const root = rootOf(input);
    const refs = attr(input, "aria-labelledby")?.slice(0, 256).trim().split(/\s+/) ?? [];
    for (const id of refs.slice(0, 4))
      parts.push(textOf(root === doc ? Document.prototype.getElementById.call(doc, id)
        : root.getElementById(id)));
    return fold(parts.join(" ")).split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  }

  function classify(input) {
    const type = input.type;
    if (!["text", "email", "tel", "number", "password"].includes(type) || !editable(input))
      return null;
    const hint = (attr(input, "autocomplete") ?? "").slice(0, 256).toLowerCase()
      .trim().split(/\s+/).filter(word => word !== "webauthn").at(-1);
    const tokens = clues(input);
    const key = tokens.join("");
    if (tokens.some(word => search.has(word) || /^(card|cc|cvv|cvc|iban|pin|ssn)$/.test(word)) ||
        sensitive.some(part => key.includes(part)) ||
        /newsletter|nieuwsbrief|subscribe|mailinglist|promo|coupon|discount|korting|postcode|zipcode|postalcode/.test(key) ||
        (tokens.some(word => codes.has(word)) && tokens.some(word => harmless.has(word))) ||
        !["", "on", "off", "username", "email", "current-password", "new-password",
          "one-time-code"].includes(hint)) return null;

    let role;
    if (type === "password") {
      if (hint === "username" || hint === "email" || hint === "one-time-code") return null;
      if (hint === "current-password") role = "CurrentPassword";
      else if (/confirm|repeat|again|herhaal|herhalen|bevestig|wiederhol|bestatig|repet|erneut/.test(key))
        role = "Confirmation";
      else if (hint === "new-password" || /new|nieuw|neue|nouveau|nueva|nova/.test(key))
        role = "NewPassword";
      else if (/current|existing|old|huidig|oud|aktuell|altes|ancien/.test(key))
        role = "CurrentPassword";
      else role = "Password";
    } else if (hint === "current-password" || hint === "new-password") return null;
    else if (hint === "username") role = "Username";
    else if (hint === "one-time-code" || /otp|2fa|mfa|twofactor|onetime|authenticator|verificationcode|verificatiecode|bestatigungscode|securitycode|验证码|驗證碼/.test(key))
      role = "Code";
    else if (type === "email" || hint === "email" || /email|mailadres|username|userid|gebruikersnaam|benutzername|nomdutilisateur|nombredeusuario|login/.test(key))
      role = "Username";
    else if (input.maxLength === 1 && /^(digit|code)?[0-9]*$/.test(key)) role = "Digit";
    else if (type === "text" && !tokens.length) role = "Plain";
    else return null;
    const min = input.minLength < 0 ? null : input.minLength;
    const max = input.maxLength < 0 ? null : input.maxLength;
    const patterned = !!attr(input, "pattern");
    return { input, type, role, min, max, patterned };
  }

  function describe(owner, group, focus, singles) {
    if (!group.length || group.length > 32) return null;
    const by = role => group.filter(f => f.role === role);
    if (by("Plain").length) {
      if (group.length !== 2 || group[0].role !== "Plain" || group[1].type !== "password")
        return null;
      group[0].role = "Username";
    }
    const fresh = by("NewPassword");
    if (fresh.length === 2) fresh[1].role = "Confirmation";
    const plain = by("Password");
    if (plain.length === 1)
      plain[0].role = by("Confirmation").length && !fresh.length ? "NewPassword" : "CurrentPassword";
    const split = group.filter(f => f.role === "Digit" || f.role === "Code");
    if (split.length > 1 || split[0]?.max === 1) {
      if (!by("Code").length || singles !== split.length || split.length < 4 || split.length > 10 ||
          split.some(f => f.max !== 1)) return null;
      for (const f of split) f.role = "Code";
    }
    if (group.some(f => f.role === "Digit" || f.role === "Password" ||
        (f.role !== "Code" && by(f.role).length !== 1) ||
        f.max === 0 || (f.max !== null && f.min > f.max))) return null;
    const [password] = by("NewPassword"), [again] = by("Confirmation");
    if (again && (!password || group.indexOf(again) < group.indexOf(password) ||
        Math.max(again.min, password.min) > Math.min(again.max ?? Infinity, password.max ?? Infinity)))
      return null;
    const current = by("CurrentPassword").length;
    const name = by("Username").length;
    const purpose = password ? (current ? "Change" : "NewAccount")
      : current ? (name ? "SignIn" : "CurrentPassword") : name ? "Username" : "Code";
    const fields = group.map(({ input, role, min, max, patterned }) =>
      ({ id: identity(input), role, min, max, patterned }));
    const focused = group.some(f => f.input === focus) ? identity(focus) : null;
    return { id: identity(owner), purpose, fields, focused };
  }

  function sameOriginAction(raw, origin) {
    if (!raw) return true;
    try {
      const url = new URL(raw, page("baseURI"));
      return url.protocol === "https:" && url.origin === origin;
    } catch {
      return false;
    }
  }

  function inspect() {
    const address = new URL(page("URL"));
    const groups = new Map(), singles = new Map(), blocked = new Set(), roots = [doc];
    const forms = [], inputs = new Map(), types = [];
    if (view.document !== doc || address.protocol !== "https:" || page("visibilityState") !== "visible")
      return { forms, inputs, types, roots };
    let count = 0, nodes = 0;
    const focus = active();
    for (const root of roots) {
      const elements = walker(root, 1);
      for (let el; (el = elements.nextNode());) {
        if (++nodes > 20000) return null;
        const inner = shadow.call(el);
        if (inner) {
          if (roots.length >= 128) return null;
          roots.push(inner);
        }
        const kind = tag.call(el);
        if (kind !== "input" && kind !== "button") continue;
        if (kind === "input" && ++count > 2000) return null;
        const form = el.form;
        if (form && !sameOriginAction(attr(el, "formaction"), address.origin)) blocked.add(form);
        if (!(el instanceof HTMLInputElement)) continue;
        const owner = form ?? parent.call(el) ?? root;
        if (el.maxLength === 1) singles.set(owner, (singles.get(owner) ?? 0) + 1);
        const field = classify(el);
        if (!field) continue;
        if (!groups.has(owner)) groups.set(owner, []);
        groups.get(owner).push(field);
      }
    }
    for (const [owner, group] of groups) {
      if (blocked.has(owner) || (owner instanceof Element &&
          (!sameOriginAction(attr(owner, "action"), address.origin) ||
           attr(owner, "role") === "search" ||
           /newsletter|nieuwsbrief|subscribe|search/.test(fold(
             [attr(owner, "id"), attr(owner, "name"), attr(owner, "aria-label")].join(" ")
           ))))) continue;
      const form = describe(owner, group, focus, singles.get(owner));
      if (!form) continue;
      if (forms.length === 8) return null;
      forms.push(form);
      for (const field of group) {
        inputs.set(identity(field.input), field.input);
        types.push(field.type);
      }
    }
    return { forms, inputs, types, roots };
  }

  let revision = 0, previous;
  function snapshot() {
    let found;
    try {
      found = inspect();
    } catch {
      // A detached document or an unavailable DOM primitive invalidates all targets.
    }
    const { forms = [], inputs, types, roots = [doc] } = found ?? {};
    const overflow = !found;
    const signature = JSON.stringify([overflow, forms, types]);
    if (signature !== previous) {
      previous = signature;
      revision++;
    }
    return { report: { revision, overflow, forms }, inputs, roots };
  }

  return { scan: () => snapshot().report };
}
