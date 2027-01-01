// MLF1 uses the same socket and writer as ordinary traffic. Only the header
// is JSON. A profile route is outside the private frame on the return trip.
const formRoles = ["Username", "CurrentPassword", "NewPassword", "Confirmation", "Code"];
const formPurposes = ["SignIn", "Username", "CurrentPassword", "NewAccount", "Change", "Code"];
const formId = n => Number.isSafeInteger(n) && n > 0;
const formLimit = n => n === null || (Number.isInteger(n) && n >= 0 && n <= 0xffffffff);

function formFields(fields) {
  return Array.isArray(fields) && fields.length > 0 && fields.length <= 32 &&
    fields.every((f, index) => formId(f.id) && formRoles.includes(f.role) &&
      formLimit(f.min) && formLimit(f.max) && typeof f.patterned === "boolean" &&
      fields.findIndex(other => other.id === f.id) === index);
}

function formBodyLength(header) {
  const keys = Object.keys(header);
  if (keys.length !== 1) return -1;
  const [kind] = keys;
  const data = header[kind];
  if (kind === "Watch")
    return formId(data.generation) && typeof data.forms === "boolean" &&
      typeof data.submits === "boolean" ? 0 : -1;
  if (!formId(data.ticket)) return -1;
  if (["Drop", "InspectUsername", "Take"].includes(kind)) return 0;
  if (!["Prepare", "Fill", "Capture"].includes(kind)) return -1;
  const { target, lengths } = data;
  if (!formId(target.id) || !formId(target.revision) || !formFields(target.fields) ||
      !formPurposes.includes(target.purpose)) return -1;
  if (kind !== "Fill") return 0;
  const roles = [...new Set(target.fields.map(field => field.role))];
  if (!Array.isArray(lengths) || roles.length !== lengths.length) return -1;
  let total = 0;
  for (const [index, pair] of lengths.entries()) {
    if (!Array.isArray(pair) || pair.length !== 2 || pair[0] !== roles[index] ||
        !Number.isInteger(pair[1]) || pair[1] < 1 || pair[1] > 4096) return -1;
    total += pair[1];
  }
  return total;
}

function formPacket(control) {
  const prefix = new DataView(new ArrayBuffer(12));
  let part = new Uint8Array(prefix.buffer), offset = 0, id, header;
  return {
    clear() { part.fill(0); },
    read(bytes) {
      try {
        const size = Math.min(bytes.length, part.length - offset);
        part.set(bytes.subarray(0, size), offset);
        offset += size;
        if (offset < part.length) return size;
        offset = 0;
        if (part.buffer === prefix.buffer) {
          id = prefix.getUint32(4, true);
          const length = prefix.getUint32(8, true);
          if (prefix.getUint32(0) !== 0x4d4c4631 || manager !== !!id ||
              !length || length > 32768) throw 0;
          part = new Uint8Array(length);
          return size;
        }
        if (!header) {
          header = JSON.parse(decode.decode(part));
          const length = formBodyLength(header);
          if (length < 0) throw 0;
          part = new Uint8Array(length);
          if (length) return size;
        }
        // The function cannot be forged by a JSON control. The blocker or
        // a starting window can defer metadata, never a secret for later.
        let body = part;
        const command = { privateForms: receive => receive(header, body) };
        try {
          control(manager ? { Send: { id, command } } : command);
        } finally {
          body.fill(0);
          body = null;
        }
        this.done = true;
        return size;
      } catch {
        part.fill(0);
        throw new Error("Invalid form transfer.");
      }
    },
  };
}

function sendForm(event, body = new Uint8Array()) {
  const bytes = encode.encode(JSON.stringify(event));
  if (bytes.length > 32768) return;
  const packet = new DataView(new ArrayBuffer(8 + bytes.length + body.length));
  packet.setUint32(0, 0x4d4c4631);
  packet.setUint32(4, bytes.length, true);
  const out = new Uint8Array(packet.buffer, 8);
  out.set(bytes);
  out.set(body, bytes.length);
  transmit(packet.buffer);
  // The socket has copied the packet.
  if (body.length) out.fill(0);
}

// A report is an untrusted hint. Copy only recognized metadata, and derive
// the document, origin and policy generation entirely in the parent.
function cleanForms(report) {
  if (!formId(report?.revision) || typeof report.overflow !== "boolean" ||
      !Array.isArray(report.forms) || report.forms.length > 8) return null;
  const forms = [];
  for (const { id, purpose, focused, fields } of report.forms) {
    if (!formId(id) || forms.some(f => f.id === id) || !formPurposes.includes(purpose) ||
        !formFields(fields) || (focused !== null && !fields.some(f => f.id === focused)))
      return null;
    forms.push({
      id, purpose, focused,
      fields: fields.map(({ id, role, min, max, patterned }) =>
        ({ id, role, min, max, patterned })),
    });
  }
  return { forms, revision: report.revision, overflow: report.overflow };
}

// A box only places a button over the focused field of the report the shell
// already has. Copy exactly its integers, within the limits the shell checks.
function cleanField(box, report) {
  const side = n => Number.isInteger(n) && n >= 1 && n <= 16384;
  const offset = n => Number.isInteger(n) && Math.abs(n) <= 1 << 20;
  if (!report || report.overflow || box?.revision !== report.revision || !formId(box.field) ||
      !report.forms.some(form => form.focused === box.field) ||
      !offset(box.x) || !offset(box.y) || !side(box.width) || !side(box.height) ||
      !side(box.view_width) || !side(box.view_height)) return null;
  const { revision, field, x, y, width, height, view_width, view_height } = box;
  return { revision, field, x, y, width, height, view_width, view_height };
}

// The child describes the submitted login but never names its document. Only
// a username with one password can become a question.
function cleanOffer(data, document) {
  const source = data?.source;
  const password = { SignIn: "CurrentPassword", NewAccount: "NewPassword", Change: "NewPassword" };
  const roles = ["Username", password[source?.purpose]];
  if (!formId(data?.id) || !formId(source?.revision) || !formId(source.id) ||
      !formFields(source.fields) || source.fields.length !== 2 ||
      !roles.every(role => source.fields.some(f => f.role === role)) ||
      !(data.remaining > 0 && data.remaining <= 120000)) return null;
  const { revision, id, purpose } = source;
  const fields = source.fields.map(({ id, role, min, max, patterned }) =>
    ({ id, role, min, max, patterned }));
  return { id: data.id, roles, remaining: data.remaining,
    source: { document, revision, id, purpose, fields } };
}

function validLogin({ lengths, bytes }, roles) {
  return ArrayBuffer.isView(bytes) && bytes.BYTES_PER_ELEMENT === 1 &&
    Array.isArray(lengths) && lengths.length === 2 &&
    lengths.every(([role, size], i) =>
      role === roles[i] && Number.isInteger(size) && size > 0 && size <= 4096) &&
    lengths[0][1] + lengths[1][1] === bytes.length;
}

function sameMetadata(actual, expected) {
  return !!actual && Object.keys(expected).every(key => expected[key] === actual[key]);
}

function matchesReport(target, page) {
  if (!page?.report || page.report.overflow || page.report.revision !== target.revision ||
      !sameMetadata(target.document, page.document)) return false;
  const form = page.report.forms.find(f => f.id === target.id && f.purpose === target.purpose);
  if (!form?.focused || !target.fields.some(f => f.id === form.focused)) return false;
  let next = 0;
  for (const field of form.fields) {
    if (sameMetadata(target.fields[next], field)) next++;
  }
  return next === target.fields.length;
}

function formOrigin(source) {
  const security = browser.securityUI;
  const wp = Ci.nsIWebProgressListener;
  if (!source?.isCurrentGlobal || !source.isActiveInTab ||
      !source.documentPrincipal?.isContentPrincipal || !formId(source.innerWindowId) ||
      !security.isSecureContext || !security.secInfo?.serverCert ||
      security.secInfo.errorCode !== 0 || !(security.state & wp.STATE_IS_SECURE) ||
      security.state & (wp.STATE_IS_BROKEN | wp.STATE_CERT_USER_OVERRIDDEN |
        wp.STATE_LOADED_MIXED_ACTIVE_CONTENT | wp.STATE_LOADED_MIXED_DISPLAY_CONTENT))
    return null;
  const url = source.documentURI?.spec;
  if (!web(url) || !url.startsWith("https://") || browser.currentURI?.spec !== url) return null;
  const origin = new URL(url).origin;
  return origin.length <= 512 && origin === source.documentPrincipal.originNoSuffix ? origin : null;
}

function makeForms(eligible, loading = () => false) {
  let page, choice, pending, offer, offers = 0, epoch = 0, last = 0, focused = false, inspected = false;
  function current(owner) {
    try {
      return !!owner && owner === page && focused && !inspected &&
        !loading() && eligible(owner.document.top) && owner.source === browser.browsingContext.currentWindowGlobal &&
        formOrigin(owner.source) === owner.document.origin;
    } catch {
      return false;
    }
  }

  // The typed login itself stays in the child until Take. Forgetting an
  // offer must clear it there too, also when its question was never shown.
  function forget() {
    const old = offer;
    offer = null;
    if (!old) return;
    clearTimeout(old.timer);
    try {
      old.owner.actor.sendAsyncMessage("FormForget", { epoch: old.owner.epoch, id: old.id });
    } catch {
      // The actor and its login are already gone.
    }
  }

  function stop() {
    forget();
    const old = page;
    pending = page = choice = null;
    try {
      old?.actor.sendAsyncMessage("FormStop", { epoch: old.epoch });
    } catch {
      // The actor can disappear before its page is retired.
    }
  }

  function propose(data) {
    forget();
    const owner = page;
    const found = owner.submits && cleanOffer(data, owner.document);
    if (!found) {
      // Nobody can ask for this login, so it should not wait for its expiry.
      owner.actor.sendAsyncMessage("FormForget", { epoch: owner.epoch, id: data.id });
      return;
    }
    const ticket = ++offers;
    const held = offer = {
      ...found, ticket, owner, expires: ChromeUtils.now() + found.remaining,
    };
    held.timer = setTimeout(() => {
      if (offer !== held) return;
      forget();
      if (held.taken) refuse(ticket);
    }, found.remaining);
    sendForm({ Submitted: { ticket, source: found.source } });
  }

  // Each ticket releases at most one login, and only to the exact document
  // that the owner was asked about.
  function take({ ticket }) {
    if (!page?.submits) return refuse(ticket, "Unsupported");
    if (offer?.ticket !== ticket || offer.taken) return refuse(ticket);
    const { owner, id, roles, expires } = offer;
    if (!current(owner) || ChromeUtils.now() >= expires) {
      forget();
      return refuse(ticket);
    }
    offer.taken = true;
    try {
      owner.actor.sendAsyncMessage("FormTake", { epoch: owner.epoch, id, ticket, roles });
    } catch {
      forget();
      refuse(ticket);
    }
  }

  function release(data) {
    const held = offer;
    if (!held?.taken || held.ticket !== data.ticket) return;
    offer = null;
    clearTimeout(held.timer);
    if (ChromeUtils.now() >= held.expires || !validLogin(data, held.roles))
      return refuse(held.ticket);
    const lengths = data.lengths.map(([role, size]) => [role, size]);
    sendForm({ Values: { ticket: held.ticket, lengths } }, data.bytes);
  }

  listenToForms(browser, (source, data, name) => {
    try {
      if (!current(page) || page.source !== source || page.epoch !== data?.epoch) return;
      if (name === "FormOffer") return propose(data);
      if (name === "FormLogin") return release(data);
      if (!page.forms) return;
      if (name === "FormField") {
        const box = cleanField(data.box, page.report);
        if (box) sendForm({ Field: { document: page.document, ...box } });
        return;
      }
      const report = cleanForms(data.report);
      if (!report || report.revision < page.least) return;
      page.report = report;
      page.least = report.revision + 1;
      if (choice && !choice.sent) choice = null;
      sendForm({ Forms: { document: page.document, ...report } });
    } catch {
      stop();
    } finally {
      if (name === "FormLogin") data?.bytes?.fill?.(0);
    }
  });

  function watch({ forms, submits, generation }) {
    stop();
    if (!forms && !submits) return;
    try {
      const source = browser.browsingContext.currentWindowGlobal;
      const origin = formOrigin(source);
      if (origin && focused && !inspected && eligible(source.innerWindowId)) {
        // The title and even autofocus can arrive before STATE_STOP. Only
        // observation may wait, and only for this already committed document.
        if (loading()) {
          pending = { source, forms, submits, generation };
          return;
        }
        const top = source.innerWindowId;
        const document = { generation, top, frame: top, frame_id: 0, top_origin: origin, origin };
        const actor = source.getActor("Mellow");
        page = { document, source, actor, forms, submits, epoch: ++epoch, least: 1 };
        actor.sendAsyncMessage("FormWatch", { document, epoch, forms, submits });
      }
    } catch {
      stop();
    }
    sendForm({ Capabilities: {
      fill: !!page && forms, capture: false, submits: !!page && submits, frames: false,
    } });
  }

  function refuse(ticket, reason = "Stale") {
    sendForm({ Refused: { ticket, reason } });
  }

  async function prepare({ ticket, target }) {
    if (ticket <= last || !current(page) || !matchesReport(target, page))
      return refuse(ticket);
    last = ticket;
    const owner = page;
    const request = choice = { ticket, target, expires: ChromeUtils.now() + 60000 };
    let ready;
    try {
      ready = await owner.actor.sendQuery("FormPrepare", {
        epoch, ticket, target: { ...target, document: owner.document },
      });
    } catch {
      // A detached actor cannot acknowledge preparation.
    }
    if (choice !== request) return;
    if (ready !== true || !current(owner) || ChromeUtils.now() >= request.expires) {
      choice = null;
      return refuse(ticket);
    }
    request.ready = true;
    sendForm({ Prepared: { ticket, target } });
  }

  async function fill({ ticket, target, lengths }, bytes) {
    const request = choice;
    const owner = page;
    if (!bytes || !request?.ready || request.sent || request.ticket !== ticket ||
        ChromeUtils.now() >= request.expires || !current(owner) ||
        !matchesReport(target, owner) || JSON.stringify(target) !== JSON.stringify(request.target))
      return refuse(ticket);
    request.sent = true;
    let result;
    try {
      // Gecko structured-clones the bytes during sendQuery. The socket reader
      // clears the original as soon as this synchronous dispatch returns.
      result = await owner.actor.sendQuery("FormFill", { epoch, ticket, lengths, bytes });
    } catch {
      // A lost acknowledgement after dispatch can mean a partial write.
    }
    if (choice !== request) return;
    choice = null;
    if (result === "Filled" && current(owner) && ChromeUtils.now() < request.expires)
      sendForm({ Filled: { ticket, roles: lengths.map(([role]) => role) } });
    else refuse(ticket, result === "Refused" ? "Stale" : "Partial");
  }

  return {
    stop,
    // A sign-in often ends with a pushState in the same document. Observation
    // and its question may outlive that, a chosen fill target may not. Nor
    // may an old report: the shell drops its copy with the address, so the
    // child describes the document again, under a revision it may repeat.
    moved(sameDocument) {
      if (!sameDocument || !page?.submits) return stop();
      if (!page.forms) return;
      const request = choice;
      choice = null;
      if (request) refuse(request.ticket, request.sent ? "Partial" : "Stale");
      if (page.report) page.least = page.report.revision;
      page.report = null;
      try {
        page.actor.sendAsyncMessage("FormRenew", { epoch: page.epoch });
      } catch {
        stop();
      }
    },
    settled() {
      if (!pending) return;
      const { source, ...request } = pending;
      pending = null;
      if (source === browser.browsingContext.currentWindowGlobal) watch(request);
    },
    focus(active) {
      focused = active;
      if (!active) stop();
    },
    inspect() {
      inspected = true;
      stop();
    },
    receive(header, bytes) {
      if (header.Watch) return watch(header.Watch);
      if (header.Prepare) return prepare(header.Prepare);
      if (header.Fill) return fill(header.Fill, bytes);
      if (header.Take) return take(header.Take);
      if (header.Drop) {
        if (offer?.ticket === header.Drop.ticket) forget();
        if (choice?.ticket === header.Drop.ticket) {
          choice = null;
          if (current(page)) page.actor.sendAsyncMessage("FormDrop", { epoch, ...header.Drop });
        }
        return;
      }
      refuse(Object.values(header)[0].ticket, "Unsupported");
    },
  };
}
