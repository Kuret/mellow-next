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
  const words = text => fold(text).split(/[^\p{L}\p{N}]+/u).filter(Boolean);

  // Names that can only mean a sign-in code, on a field or around it.
  const challenge = (tokens, key) =>
    tokens.some(word => /^(?:[th]?otp|[2t]fa|mfa|2sv)(?:code|[0-9]+)?$/.test(word)) ||
    /twofactor|twostep|onetime|authenticator|tweefactor|tweestaps|tweetraps|eenmalig|zweifaktor/.test(key);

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
    return words(parts.join(" "));
  }

  // A field that is only called "code" says nothing about its purpose. Its
  // form, the headings beside it or the page title have to.
  function challenged(owner) {
    const parts = [page("title").slice(0, 256)];
    if (owner instanceof Element) {
      for (const key of ["id", "name", "aria-label", "action"])
        parts.push((attr(owner, key) ?? "").slice(0, 256));
      const all = walker(parent.call(owner) ?? owner, 1);
      for (let seen = 0, found = 0, el; seen < 256 && found < 4 && (el = all.nextNode()); seen++) {
        if (!/^(?:h[1-3]|legend)$/.test(tag.call(el))) continue;
        parts.push(textOf(el));
        found++;
      }
    }
    const tokens = words(parts.join(" "));
    const key = tokens.join("");
    return challenge(tokens, key) || /verificat|verifi[ck]ation|authenti[ck]ati|authentifi/.test(key);
  }

  function classify(input) {
    const type = input.type;
    if (!["text", "email", "tel", "number", "password"].includes(type) || !editable(input))
      return null;
    const hint = (attr(input, "autocomplete") ?? "").slice(0, 256).toLowerCase()
      .trim().split(/\s+/).filter(word => word !== "webauthn").at(-1);
    const tokens = clues(input);
    const key = tokens.join("");
    const named = tokens.some(word => codes.has(word));
    if (tokens.some(word => search.has(word) || /^(card|cc|cvv|cvc|iban|pin|ssn)$/.test(word)) ||
        sensitive.some(part => key.includes(part)) ||
        /newsletter|nieuwsbrief|subscribe|mailinglist|promo|coupon|discount|korting|postcode|zipcode|postalcode/.test(key) ||
        // "de" and "en" name a language after a code word, as in "code-de".
        // Before one they are Dutch or German for "the" and "and".
        (named && tokens.some((word, i) => harmless.has(word) &&
          (!/^(?:de|en)$/.test(word) || codes.has(tokens[i - 1])))) ||
        !["", "on", "off", "username", "email", "current-password", "new-password",
          "one-time-code"].includes(hint)) return null;

    const code = challenge(tokens, key) ||
      /verificationcode|authenticationcode|verificatiecode|authenticatiecode|bevestigingscode|inlogcode|bestatigungscode|验证码|驗證碼/.test(key) ||
      (named && tokens.some(word =>
        /^(?:verification|authentication|verificatie|authenticatie|sms)$/.test(word)));
    let role;
    if (type === "password") {
      if (hint === "username" || hint === "email" ||
          /recoverycode|securitycode|herstelcode/.test(key)) return null;
      if (hint === "one-time-code") role = "Code";
      else if (code) {
        if (hint === "current-password" || hint === "new-password") return null;
        role = "Bare";
      } else if (hint === "current-password") role = "CurrentPassword";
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
    else if (named && type !== "email" && ["", "on", "off"].includes(hint)) role = "Bare";
    else if (type === "text" && !tokens.length) role = "Plain";
    else return null;
    const min = input.minLength < 0 ? null : input.minLength;
    const max = input.maxLength < 0 ? null : input.maxLength;
    const patterned = attr(input, "pattern") !== null || attr(input, "passwordrules") !== null;
    return { input, type, role, min, max, patterned, masked: named && type === "password" };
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
    for (let [owner, group] of groups) {
      if (blocked.has(owner) || (owner instanceof Element &&
          (!sameOriginAction(attr(owner, "action"), initialOrigin) ||
           attr(owner, "role") === "search" ||
           /newsletter|nieuwsbrief|subscribe|search/.test(fold(
             [attr(owner, "id"), attr(owner, "name"), attr(owner, "aria-label")].join(" ")
           ))))) continue;
      const bare = group.filter(f => f.role === "Bare");
      if (bare.length === 1 && group.length === 1 && challenged(owner)) bare[0].role = "Code";
      else if (bare.length) group = group.filter(f => f.role !== "Bare");
      // A challenge may mask its only code field. Never send the account
      // password there, or reinterpret an explicit password instruction.
      if (group.some(f => f.masked && f.role !== "Code") && challenged(owner)) {
        if (group.length !== 1 || group[0].role !== "Password") continue;
        group[0].role = "Code";
      }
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
        typed.delete(input);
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

  // Save suggestions stay off until watchSubmits(). Typing is tracked by node
  // and event type only. Values are read once, at a trusted submission.
  // All bounds are in milliseconds.
  const HOLD = 120000, ANSWER = 30000, GESTURE = 1000, SETTLE = 1000, POLL = 250;
  let typed = new WeakSet(), endSubmits, pending, candidates = 0;

  function discard() {
    if (pending?.timer !== undefined) view.clearTimeout(pending.timer);
    pending = undefined;
  }

  // Ignore overlays and scrolling here. A covered form has not disappeared.
  function shown(input) {
    if (!input.isConnected) return false;
    const box = input.getBoundingClientRect();
    return box.width > 0 && box.height > 0 && view.getComputedStyle(input).visibility === "visible";
  }

  function passwordShown() {
    for (const [el] of elements([doc]))
      if (el instanceof HTMLInputElement && el.type === "password" && shown(el)) return true;
    return false;
  }

  // onOffer({id, source, remaining}) announces a submitted login once its form
  // is gone. It never carries a value. source lacks the document, which only
  // the adapter can verify. guard() must confirm that suggestions are enabled
  // for this site and that this exact document still has the focused pane.
  function watchSubmits(onOffer, guard) {
    endSubmits?.();
    if (typeof onOffer !== "function" || typeof guard !== "function") return;
    let gesture;
    const shadows = new Set();
    const now = () => view.performance.now();

    function type(event) {
      const input = event.composedPath()[0];
      // A script wrote this value. It can be fill() in another instance.
      if (!event.isTrusted) return void typed.delete(input);
      // Typing after a submission means a correction, not a finished sign-in.
      if (pending && !pending.offered) discard();
      const kind = event.inputType ?? "";
      // Browser autofill and restored values use insertReplacementText.
      if (kind === "insertReplacementText") typed.delete(input);
      else if (/^(insert|delete)/.test(kind)) typed.add(input);
    }

    function press(event) {
      if (!event.isTrusted) return;
      const path = event.composedPath();
      let form;
      if (event.type === "keydown") {
        if (event.key !== "Enter" || event.repeat || event.isComposing) return;
        if (path[0] instanceof HTMLInputElement) form = path[0].form;
      } else {
        const control = path.slice(0, 16).find(node => node instanceof Element &&
          ["button", "input"].includes(tag.call(node)));
        if (["submit", "image"].includes(control?.type)) form = control.form;
      }
      // After another action, a vanished form no longer means a sign-in.
      if (!pending?.offered) discard();
      gesture = form ? { form, until: now() + GESTURE } : undefined;
      // A submit event does not leave its shadow root.
      const root = form && rootOf(form);
      if (root && root !== doc && !shadows.has(root)) {
        shadows.add(root);
        root.addEventListener("submit", submitted, true);
      }
    }

    // requestSubmit() also produces a trusted event, so the user must have
    // pressed this form's submit button or Enter in one of its fields first.
    function submitted(event) {
      if (!event.isTrusted) return;
      const started = gesture;
      gesture = undefined;
      discard();
      try {
        if (started && now() < started.until && event.composedPath()[0] === started.form)
          hold(started.form);
      } catch {
        discard();
      }
    }

    function hold(owner) {
      if (!Document.prototype.hasFocus.call(doc)) return;
      const { report, inputs } = snapshot();
      const form = report.forms.find(f => f.id === identity(owner));
      if (!form) return;
      const intended = ["Change", "NewAccount"].includes(form.purpose)
        ? "NewPassword" : "CurrentPassword";
      const fields = form.fields.filter(f => f.role === "Username" || f.role === intended);
      if (fields.length !== 2 || fields[0].role !== "Username") return;
      const [name, pass] = fields.map(f => inputs.get(f.id));
      if (!typed.has(pass) || guard() !== true) return;
      const username = nativeValue.get.call(name), password = nativeValue.get.call(pass);
      if (!username || !password || !valid(username) || !valid(password)) return;
      const at = now();
      pending = {
        id: ++candidates, at, input: pass, username, password,
        source: { revision: report.revision, id: form.id, purpose: form.purpose, fields },
      };
      wait(POLL);
    }

    function wait(delay) {
      pending.timer = view.setTimeout(check, delay);
    }

    // Poll only while a submitted login waits for its form to disappear. A
    // stylesheet can hide a form without a mutation. Forms often vanish behind
    // a spinner and return with an error, so wait until the page settles.
    function check() {
      if (!pending) return;
      pending.timer = undefined;
      try {
        const age = now() - pending.at;
        if (pending.offered || age >= ANSWER || origin() !== initialOrigin ||
            page("visibilityState") !== "visible") return discard();
        if (shown(pending.input)) {
          pending.gone = undefined;
          return wait(POLL);
        }
        pending.gone ??= now();
        if (now() - pending.gone < SETTLE) return wait(POLL);
        if (passwordShown() || guard() !== true) return discard();
        pending.offered = true;
        pending.input = undefined;
        const { id, source } = pending, remaining = HOLD - age;
        wait(remaining);
        onOffer({ id, source, remaining });
      } catch {
        discard();
      }
    }

    // A login never crosses a navigation, nor stays behind in a document
    // kept for back and forward.
    function leave(event) {
      if (!event.isTrusted) return;
      gesture = undefined;
      discard();
    }

    const events = [["input", type], ["click", press], ["keydown", press],
      ["submit", submitted], ["pagehide", leave]];
    for (const [name, fn] of events) view.addEventListener(name, fn, true);
    endSubmits = () => {
      for (const [name, fn] of events) view.removeEventListener(name, fn, true);
      for (const root of shadows) root.removeEventListener("submit", submitted, true);
      gesture = endSubmits = undefined;
      typed = new WeakSet();
      discard();
    };
  }

  // Only after the owner confirms the save in the shell. Consume the values
  // on the private channel, like capture(). Clear before running the guard, so
  // a refusal or a nested call cannot leave them for a second attempt.
  function take(id, guard) {
    if (!pending?.offered || pending.id !== id) return null;
    const { at, username, password } = pending;
    discard();
    try {
      return typeof guard === "function" && guard() === true &&
        view.performance.now() - at < HOLD ? { username, password } : null;
    } catch {
      return null;
    }
  }

  function drop(id) {
    if (pending?.id === id) discard();
  }

  // Only watch(callback) starts observation. Coalesce each batch, allow a
  // short burst for newly rendered forms and keep one trailing refresh.
  let disconnect, reports = 0;
  const recent = [];
  function stop() {
    disconnect?.();
    endSubmits?.();
    previous = undefined;
  }

  function watch(callback, fieldCallback) {
    disconnect?.();
    let lastBox;
    function position({ report, inputs }) {
      if (typeof fieldCallback !== "function" || report.overflow) return;
      const field = report.forms.find(f => f.focused)?.focused;
      if (!field) {
        lastBox = undefined;
        return;
      }
      const rect = inputs.get(field).getBoundingClientRect();
      const box = {
        revision: report.revision, field,
        x: Math.round(rect.left), y: Math.round(rect.top),
        width: Math.round(rect.width), height: Math.round(rect.height),
        view_width: Math.round(view.innerWidth), view_height: Math.round(view.innerHeight),
      };
      if (![box.width, box.height, box.view_width, box.view_height].every(n => n > 0 && n <= 16384) ||
          !(Math.abs(box.x) <= 1048576 && Math.abs(box.y) <= 1048576)) return;
      const key = JSON.stringify(box);
      if (lastBox === key) return;
      lastBox = key;
      fieldCallback(box);
    }
    // Stop scanning arbitrary page mutations at the budget. The focused
    // button still needs bounded focus and viewport updates in a long-lived
    // document. A plain chooser watch gets a single fresh scan.
    const tracking = typeof fieldCallback === "function";
    if (reports >= 8 && !tracking) {
      const current = snapshot();
      callback(current.report);
      position(current);
      return;
    }
    let timer, sent, closed = false;
    const events = ["focusin", "focusout", "visibilitychange", "resize", "scroll"];
    const observer = new view.MutationObserver(schedule);
    const resize = tracking && view.ResizeObserver
      ? new view.ResizeObserver(schedule) : null;
    let observed;
    function close() {
      closed = true;
      resize?.disconnect();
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
      const current = snapshot();
      const { report, roots } = current;
      if (resize) {
        const input = current.inputs?.get(report.forms.find(f => f.focused)?.focused);
        if (input !== observed) {
          resize.disconnect();
          if (input) resize.observe(input);
          observed = input;
        }
      }
      observer.disconnect();
      if (reports < 8) for (const root of roots) observer.observe(root, {
        subtree: true, childList: true, characterData: true,
        attributeFilter: [
          "action", "formaction", "form", "type", "autocomplete", "disabled", "readonly",
          "inert", "hidden", "class", "style", "role", "aria-disabled", "aria-hidden",
          "aria-label", "aria-labelledby", "for", "placeholder", "title", "id", "name",
          "maxlength", "minlength", "pattern", "passwordrules", "href",
        ],
      });
      if (sent !== report.revision) {
        sent = report.revision;
        if (reports < 8 && ++reports === 8) {
          if (tracking) observer.disconnect();
          else close();
        }
        callback(report);
      }
      position(current);
    }
    disconnect = close;
    for (const event of events) view.addEventListener(event, schedule, true);
    publish();
  }

  return {
    scan: () => snapshot().report, watch, stop, prepare, fill, capture,
    watchSubmits, take, drop,
  };
}
