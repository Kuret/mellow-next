// Only the top frame in WebKit's isolated MellowPage world runs this.
// Idle until GPUI requests the visible document. Never serialize markup,
// attributes other than names, nested frames, field values or editor text.
(() => {
  "use strict";
  const channel = window.webkit.messageHandlers.reader;
  const sink = window.webkit.messageHandlers.reading;
  const encoder = new TextEncoder();
  const ids = new WeakMap();
  const roles = new Map(Object.entries({
    heading: "Heading", button: "Button", link: "Link", checkbox: "CheckBox",
    radio: "Radio", switch: "Switch", textbox: "TextField", searchbox: "Search",
    combobox: "ComboBox", list: "List", listitem: "ListItem", img: "Image",
    navigation: "Navigation", main: "Main", region: "Region", dialog: "Dialog",
    alert: "Alert", status: "Status", progressbar: "Progress", slider: "Slider",
    tab: "Tab", menuitem: "MenuItem", table: "Table", row: "Row", cell: "Cell",
    columnheader: "ColumnHeader", rowheader: "RowHeader", article: "Article",
    banner: "Banner", form: "Form", contentinfo: "Footer", complementary: "Complementary",
    separator: "Separator",
  }));
  const tags = new Map(Object.entries({
    button: "Button", img: "Image", nav: "Navigation", main: "Main",
    article: "Article", form: "Form", footer: "Footer", header: "Banner",
    dialog: "Dialog", ul: "List", ol: "List", li: "ListItem", aside: "Complementary",
    select: "ComboBox", textarea: "Multiline", progress: "Progress",
    table: "Table", tr: "Row", td: "Cell", th: "ColumnHeader", hr: "Separator",
  }));
  const leaves = new Set(["Heading", "Link", "Button", "CheckBox", "Radio",
    "Switch", "TextField", "Password", "Search", "Multiline", "ComboBox",
    "Image", "Progress", "Slider", "Tab", "MenuItem"]);
  const fields = "input,textarea,select,option,datalist,[contenteditable]:not([contenteditable=false i])," +
    "[role=textbox i],[role=searchbox i],[role=combobox i]";
  const excluded = "head,script,style,noscript,template,object,embed,iframe,canvas,svg," +
    "input[type=hidden i],[inert],[hidden],[aria-hidden=true i]";
  const activate = new Set(["Button", "Link", "CheckBox", "Radio", "Switch"]);
  const events = ["focusin", "focusout", "input", "change", "click", "toggle", "resize"];
  let serial = 0, cycle = 0, timer = null, last = "";
  let generation = 0, token = "", targets = new Map();

  function skip(el) {
    if (el.matches(excluded)) return true;
    if (el.parentElement?.matches("details:not([open])") &&
        el !== el.parentElement.querySelector(":scope > summary")) return true;
    const style = getComputedStyle(el);
    return style.display === "none" || style.visibility !== "visible" ||
      style.contentVisibility === "hidden";
  }

  function exposed(el) {
    if (!el || el.getRootNode() !== document) return false;
    for (let p = el, depth = 0; p; p = p.parentElement) {
      if (++depth > 96 || skip(p)) return false;
      if (p !== el && (p.isContentEditable || p.matches(fields))) return false;
    }
    return true;
  }

  function roleOf(el) {
    if (el.matches("input[type=password i]")) return "Password";
    if (el.isContentEditable) return "Multiline";
    const role = el.getAttribute("role")?.trim().toLowerCase().split(/\s+/)[0];
    if (roles.has(role)) return roles.get(role);
    if (role === "none" || role === "presentation") return null;
    if (el.matches("summary")) return "Button";
    if (el.matches("h1,h2,h3,h4,h5,h6")) return "Heading";
    if (el.matches("a[href],area[href]")) return "Link";
    if (el.matches("th[scope=row i]")) return "RowHeader";
    if (el instanceof HTMLInputElement) {
      switch (el.type) {
        case "checkbox": return "CheckBox";
        case "radio": return "Radio";
        case "range": return "Slider";
        case "search": return "Search";
        case "button": case "reset": case "image": case "submit": return "Button";
        default: return "TextField";
      }
    }
    return tags.get(el.localName);
  }

  // Read only ordinary text nodes and bound both the descent and the work
  // done for names outside the subtree (associated labels and labelledby).
  function text(el) {
    if (!exposed(el) || el.matches(fields) || el.isContentEditable) return "";
    const walker = document.createTreeWalker(el, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, node => {
      if (node.nodeType === Node.TEXT_NODE) return NodeFilter.FILTER_ACCEPT;
      return node.matches(fields) || node.isContentEditable || skip(node)
        ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT;
    });
    let result = "";
    for (let i = 0; i < 128 && result.length < 512; i++) {
      const node = walker.nextNode();
      if (!node) break;
      if (node.nodeType === Node.TEXT_NODE) result += node.data.slice(0, 512) + " ";
    }
    return result.trim();
  }

  function name(el, role) {
    const refs = el.getAttribute("aria-labelledby")?.slice(0, 512).trim();
    if (refs) {
      const linked = refs.split(/\s+/).slice(0, 8).map(id => text(document.getElementById(id))).join(" ").trim();
      if (linked) return linked;
    }
    const label = el.getAttribute("aria-label") || el.getAttribute("alt");
    if (label) return label;
    if (el.matches("input,textarea,select,button") && el.labels?.length) {
      const associated = text(el.labels[0]);
      if (associated) return associated;
    }
    return (leaves.has(role) && text(el)) || el.getAttribute("title") || "";
  }

  function clean(label) {
    const value = label.slice(0, 1024).replace(/[\s\u0000-\u001f\u007f-\u009f\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]+/g, " ").trim();
    let result = "", bytes = 0;
    for (const ch of value) {
      bytes += encoder.encode(ch).length;
      if (bytes > 1024) break;
      result += ch;
    }
    return result.toWellFormed();
  }

  function describe(el, role) {
    const label = clean(role === "Text" ? el.data : name(el, role));
    if (!label && (role === "Text" || role === "Image")) return null;
    let flags = 0, level = 0;
    if (role !== "Text") {
      const attr = key => el.getAttribute("aria-" + key);
      if (document.activeElement === el) flags |= 1;
      if (el.matches(":disabled") || el.closest("[aria-disabled=true i]")) flags |= 2;
      if (el.indeterminate || attr("checked") === "mixed") flags |= 8;
      else if (el.checked || attr("checked") === "true") flags |= 4;
      if (attr("selected") === "true") flags |= 16;
      if (attr("expanded") === "true") flags |= 32;
      else if (attr("expanded") === "false") flags |= 64;
      else if (el.matches("summary") && el.parentElement?.matches("details"))
        flags |= el.parentElement.open ? 32 : 64;
      if (el.tabIndex >= 0 || el.hasAttribute("tabindex") || el.isContentEditable) flags |= 128;
      if (role === "Heading") {
        const heading = Number(attr("level") || el.localName.slice(1));
        level = Number.isInteger(heading) && heading > 0 && heading <= 9 ? heading : 0;
      }
    }
    // A changed target needs a new id even if the site reused its element.
    const dest = role === "Link" ? el.href : "";
    let prior = ids.get(el);
    if (!prior || prior.label !== label || prior.role !== role || prior.dest !== dest) {
      if (serial >= 0xffffffff) return null;
      prior = { id: ++serial, label, role, dest };
      ids.set(el, prior);
    }
    return { id: prior.id, label, flags, level, role };
  }

  function publish() {
    timer = null;
    if (!generation || !document.body) return;
    const nodes = [], active = document.activeElement;
    const next = new Map();
    let bytes = 0, visits = 0, truncated = false, found = false;
    function add(el, row) {
      const length = encoder.encode(row.label).length;
      if (nodes.length >= 384 || bytes + length > 28672) return false;
      if (row.flags & 1) found = true;
      if (row.flags & 128) next.set(row.id, el);
      nodes.push(row);
      bytes += length;
      return true;
    }
    function visit(node, depth) {
      if (truncated || ++visits > 8192 || depth > 96) {
        truncated = true;
        return;
      }
      const plain = node.nodeType === Node.TEXT_NODE;
      if (!plain && (node.nodeType !== Node.ELEMENT_NODE || skip(node))) return;
      const role = plain ? "Text" : roleOf(node);
      if (role) {
        const row = describe(node, role);
        if (row && !add(node, row)) truncated = true;
      }
      if (plain || leaves.has(role) || node.matches(fields) || node.isContentEditable) return;
      if (node.matches("details:not([open])")) {
        const summary = node.querySelector(":scope > summary");
        if (summary) visit(summary, depth + 1);
        return;
      }
      for (let child = node.firstChild; child && !truncated; child = child.nextSibling)
        visit(child, depth + 1);
    }
    if (!skip(document.documentElement)) visit(document.body, 0);
    // Keep an off-end focused control reachable even in a long document.
    if (!found && active && exposed(active)) {
      const role = roleOf(active);
      const row = role && describe(active, role);
      if (row) {
        while (!add(active, row)) {
          const removed = nodes.pop();
          next.delete(removed.id);
          bytes -= encoder.encode(removed.label).length;
          truncated = true;
        }
      }
    }
    targets = next;
    const report = JSON.stringify({ generation, nodes, truncated });
    if (last !== report) {
      last = report;
      sink.postMessage(token + " " + report);
    }
  }

  function schedule() {
    if (generation && timer === null) timer = setTimeout(publish, 75);
  }

  const observer = new MutationObserver(schedule);
  function listen(next) {
    observer.disconnect();
    clearTimeout(timer);
    timer = null;
    last = "";
    targets.clear();
    generation = next;
    for (const kind of events) {
      removeEventListener(kind, schedule, true);
      if (generation) addEventListener(kind, schedule, true);
    }
    if (generation) {
      observer.observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
      schedule();
    }
  }

  function perform(id, click) {
    const el = targets.get(id);
    if (!exposed(el)) return;
    const role = roleOf(el);
    const row = role && describe(el, role);
    if (!row || row.id !== id || (row.flags & 130) !== 128) return;
    if (click) {
      if ((row.flags & 1) && activate.has(role) && el instanceof HTMLElement)
        HTMLElement.prototype.click.call(el);
    } else {
      if (el instanceof HTMLElement) HTMLElement.prototype.focus.call(el);
    }
    schedule();
  }

  // Keep exactly one outstanding reply. Mutations never ask for commands.
  async function connect(ticket) {
    let request = "start";
    while (ticket === cycle) {
      const response = await channel.postMessage(request);
      if (ticket !== cycle || typeof response !== "string") return;
      const [doc, subscription, id, action] = response.split(" ");
      token = doc;
      request = doc + " " + subscription;
      if (+subscription !== generation) listen(+subscription);
      else if (generation && +id) perform(+id, action === "1");
    }
  }

  addEventListener("pageshow", e => {
    if (!e.isTrusted) return;
    const ticket = ++cycle;
    connect(ticket).catch(() => {
      if (cycle === ticket) listen(0);
    });
  }, true);
  addEventListener("pagehide", e => {
    if (e.isTrusted) { ++cycle; listen(0); }
  }, true);
})();
