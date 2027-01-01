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
  // DOM URLs can veto an action but never authorize one. A reused instance
  // must not follow a different origin, even on a newly requested scan.
  function origin() {
    try {
      const url = new URL(page("URL"));
      return url.protocol === "https:" ? url.origin : null;
    } catch {
      return null;
    }
  }
  const initialOrigin = origin();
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

    const code = tokens.some(word => /^(?:[th]?otp|2fa|mfa)(?:code|[0-9]+)?$/.test(word)) ||
      /twofactor|onetime|authenticator|verificationcode|verificatiecode|bestatigungscode|验证码|驗證碼/.test(key);
    let role;
    if (type === "password") {
      if (hint === "username" || hint === "email" || hint === "one-time-code" || code ||
          /recoverycode|securitycode|herstelcode/.test(key)) return null;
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
    else if (hint === "one-time-code" || code)
      role = "Code";
    else if (type === "email" || hint === "email" || /email|mailadres|username|userid|gebruikersnaam|benutzername|nomdutilisateur|nombredeusuario|login/.test(key))
      role = "Username";
    else if (input.maxLength === 1 && /^(digit|code)?[0-9]*$/.test(key)) role = "Digit";
    else if (type === "text" && !tokens.length) role = "Plain";
    else return null;
    const min = input.minLength < 0 ? null : input.minLength;
    const max = input.maxLength < 0 ? null : input.maxLength;
    const patterned = attr(input, "pattern") !== null || attr(input, "passwordrules") !== null;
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

  // Visit every element, including open shadow roots added along the way.
  // Exceeding a limit throws, so no caller can act on part of a page.
  function* elements(roots) {
    let nodes = 0;
    for (const root of roots) {
      const all = walker(root, 1);
      for (let el; (el = all.nextNode());) {
        if (++nodes > 20000) throw new RangeError("Too many elements.");
        const inner = shadow.call(el);
        if (inner) {
          if (roots.length >= 128) throw new RangeError("Too many shadow roots.");
          roots.push(inner);
        }
        yield [el, root];
      }
    }
  }

  function inspect() {
    const groups = new Map(), singles = new Map(), blocked = new Set(), roots = [doc];
    const forms = [], inputs = new Map(), types = [];
    if (view.document !== doc || !initialOrigin || origin() !== initialOrigin ||
        page("visibilityState") !== "visible")
      return { forms, inputs, types, roots };
    let count = 0;
    const focus = active();
    for (const [el, root] of elements(roots)) {
      const kind = tag.call(el);
      if (kind !== "input" && kind !== "button") continue;
      if (kind === "input" && ++count > 2000) return null;
      const form = el.form;
      if (form && !sameOriginAction(attr(el, "formaction"), initialOrigin)) blocked.add(form);
      if (!(el instanceof HTMLInputElement)) continue;
      const owner = form ?? parent.call(el) ?? root;
      if (el.maxLength === 1) singles.set(owner, (singles.get(owner) ?? 0) + 1);
      const field = classify(el);
      if (!field) continue;
      if (!groups.has(owner)) groups.set(owner, []);
      groups.get(owner).push(field);
    }
    for (const [owner, group] of groups) {
      if (blocked.has(owner) || (owner instanceof Element &&
          (!sameOriginAction(attr(owner, "action"), initialOrigin) ||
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
      // A detached document, an unavailable DOM primitive or a page over the
      // limits invalidates all targets.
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

  // target = {revision, id, purpose, fields: [{id, role}, ...]}. Require
  // an ordered subset including the focus, never a selector from the page.
  function resolve(target) {
    if (target.document && target.document.origin !== initialOrigin) return null;
    if (!Document.prototype.hasFocus.call(doc) || !Array.isArray(target.fields) ||
        !target.fields.length || target.fields.length > 32) return null;
    const { report, inputs } = snapshot();
    if (report.overflow || report.revision !== target.revision) return null;
    const form = report.forms.find(f => f.id === target.id && f.purpose === target.purpose);
    if (!form?.focused || !target.fields.some(f => f.id === form.focused)) return null;
    const selected = [];
    let index = 0;
    for (const field of form.fields) {
      const expected = target.fields[index];
      if (field.id !== expected?.id) continue;
      if (field.role !== expected.role ||
          ["min", "max", "patterned"].some(k => Object.hasOwn(expected, k) && expected[k] !== field[k]))
        return null;
      selected.push({ ...field, input: inputs.get(field.id) });
      index++;
    }
    if (index !== target.fields.length) return null;
    const codes = selected.filter(f => f.role === "Code");
    if (codes.length && codes.length !== form.fields.filter(f => f.role === "Code").length)
      return null;
    return selected;
  }

  function prepare(target) {
    try {
      return !!resolve(target);
    } catch {
      return false;
    }
  }

  const nativeValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  function valid(value) {
    if (typeof value !== "string" || value.length > 4096 || /[\0\r\n\uD800-\uDFFF]/u.test(value))
      return false;
    // Match the native UTF-8 byte limit without allocating another secret buffer.
    let bytes = 0;
    for (const char of value) {
      const code = char.codePointAt(0);
      bytes += code < 128 ? 1 : code < 2048 ? 2 : code < 65536 ? 3 : 4;
    }
    return bytes <= 4096;
  }

  // guard() must synchronously revalidate the native operation in this
  // exact context. Never pass a page function, message or user-activation
  // flag. values is private, keyed by role, with a single Code for a row.
  function fill(target, values, guard) {
    let written = 0;
    try {
      const fields = resolve(target);
      if (!fields || typeof guard !== "function") return "Refused";
      const roles = new Set(fields.map(f => f.role));
      if (Object.keys(values).length !== roles.size ||
          [...roles].some(role => !Object.hasOwn(values, role) || !valid(values[role]) || !values[role]))
        return "Refused";
      if ((roles.has("Confirmation") && values.Confirmation !== values.NewPassword) ||
          (roles.has("NewPassword") && [...roles].some(r => r !== "NewPassword" && r !== "Confirmation")))
        return "Refused";
      const digits = fields.filter(f => f.role === "Code").length;
      if (digits > 1 && (values.Code.length !== digits || !/^[0-9]+$/.test(values.Code)))
        return "Refused";
      let digit = 0;
      const parts = fields.map(f => f.role === "Code" && digits > 1
        ? values.Code[digit++] : values[f.role]);
      if (fields.some((f, i) => (f.max !== null && parts[i].length > f.max) ||
          (roles.has("NewPassword") && (f.patterned || parts[i].length < f.min))))
        return "Refused";

      function current() {
        if (guard() !== true || !prepare(target)) return false;
        for (let i = 0; i < written; i++)
          if (nativeValue.get.call(fields[i].input) !== parts[i]) return false;
        return true;
      }
      if (!current()) return "Refused";
      for (const { input } of fields) {
        nativeValue.set.call(input, parts[written]);
        written++;
        if (!current()) return "Partial";
        for (const type of ["input", "change"]) {
          input.dispatchEvent(new view.Event(type, { bubbles: true, composed: type === "input" }));
          if (!current()) return "Partial";
        }
      }
      return "Filled";
    } catch {
      return written ? "Partial" : "Refused";
    }
  }

  // Explicit native capture only. Consume the result on the private channel
  // immediately. Do not retain it in the watcher or serialize it as a report.
  function capture(target, guard) {
    try {
      const fields = resolve(target);
      if (!fields || typeof guard !== "function") return null;
      const intended = ["Change", "NewAccount"].includes(target.purpose)
        ? "NewPassword" : "CurrentPassword";
      const name = fields.find(f => f.role === "Username");
      const pass = fields.find(f => f.role === intended);
      if (!pass || fields.length !== (name ? 2 : 1) || guard() !== true || !prepare(target))
        return null;
      const username = name ? nativeValue.get.call(name.input) : "";
      const password = nativeValue.get.call(pass.input);
      if (!valid(username) || !password || !valid(password)) return null;
      return { username, password };
    } catch {
      return null;
    }
  }

  // Only watch(callback) starts observation. Coalesce each batch, allow a
  // short burst for newly rendered forms and keep one trailing refresh.
  let disconnect, reports = 0;
  const recent = [];
  function stop() {
    disconnect?.();
    previous = undefined;
  }

  function watch(callback) {
    disconnect?.();
    if (reports >= 8) return;
    let timer, sent, closed = false;
    const events = ["focusin", "focusout", "visibilitychange", "resize", "scroll"];
    const observer = new view.MutationObserver(schedule);
    function close() {
      closed = true;
      observer.disconnect();
      for (const event of events) view.removeEventListener(event, schedule, true);
      if (timer !== undefined) view.clearTimeout(timer);
      disconnect = undefined;
    }
    function delay(now) {
      while (recent.length && recent[0] <= now - 1000) recent.shift();
      return recent.length === 4 ? Math.ceil(recent[0] + 1000 - now) : 0;
    }
    function schedule() {
      if (closed || timer !== undefined) return;
      timer = view.setTimeout(refresh, Math.max(16, delay(view.performance.now())));
    }
    function refresh() {
      if (closed) return;
      timer = undefined;
      const now = view.performance.now();
      if (delay(now)) return schedule();
      recent.push(now);
      publish();
    }
    function publish() {
      const { report, roots } = snapshot();
      observer.disconnect();
      for (const root of roots) observer.observe(root, {
        subtree: true, childList: true, characterData: true,
        attributeFilter: [
          "action", "formaction", "form", "type", "autocomplete", "disabled", "readonly",
          "inert", "hidden", "class", "style", "role", "aria-disabled", "aria-hidden",
          "aria-label", "aria-labelledby", "for", "placeholder", "title", "id", "name",
          "maxlength", "minlength", "pattern", "passwordrules", "href",
        ],
      });
      if (sent === report.revision) return;
      sent = report.revision;
      if (++reports === 8) close();
      callback(report);
    }
    disconnect = close;
    for (const event of events) view.addEventListener(event, schedule, true);
    publish();
  }

  return { scan: () => snapshot().report, watch, stop, prepare, fill, capture };
}
