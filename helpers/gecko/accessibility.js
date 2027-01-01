// Read the browser's own accessibility tree in the parent process. Subscribe
// only while the host projects this page onto the platform accessibility API.
function makeReader(isVisible) {
  const role = Ci.nsIAccessibleRole;
  const state = Ci.nsIAccessibleStates;
  const byRole = new Map([
    [role.ROLE_STATICTEXT, "Text"],
    [role.ROLE_TEXT_LEAF, "Text"],
    [role.ROLE_HEADING, "Heading"],
    [role.ROLE_LINK, "Link"],
    [role.ROLE_PUSHBUTTON, "Button"],
    [role.ROLE_TOGGLE_BUTTON, "Button"],
    [role.ROLE_BUTTONDROPDOWN, "Button"],
    [role.ROLE_BUTTONMENU, "Button"],
    [role.ROLE_CHECKBUTTON, "CheckBox"],
    [role.ROLE_CHECK_MENU_ITEM, "CheckBox"],
    [role.ROLE_SWITCH, "Switch"],
    [role.ROLE_RADIOBUTTON, "Radio"],
    [role.ROLE_RADIO_MENU_ITEM, "Radio"],
    [role.ROLE_PASSWORD_TEXT, "Password"],
    [role.ROLE_ENTRY, "TextField"],
    [role.ROLE_COMBOBOX, "ComboBox"],
    [role.ROLE_EDITCOMBOBOX, "ComboBox"],
    [role.ROLE_COMBOBOX_OPTION, "Option"],
    [role.ROLE_OPTION, "Option"],
    [role.ROLE_LISTBOX, "List"],
    [role.ROLE_LIST, "List"],
    [role.ROLE_LISTITEM, "ListItem"],
    [role.ROLE_GRAPHIC, "Image"],
    [role.ROLE_NAVIGATION, "Navigation"],
    [role.ROLE_REGION, "Region"],
    [role.ROLE_DIALOG, "Dialog"],
    [role.ROLE_ALERT, "Alert"],
    [role.ROLE_STATUSBAR, "Status"],
    [role.ROLE_PROGRESSBAR, "Progress"],
    [role.ROLE_SLIDER, "Slider"],
    [role.ROLE_PAGETAB, "Tab"],
    [role.ROLE_MENUITEM, "MenuItem"],
    [role.ROLE_TABLE, "Table"],
    [role.ROLE_ROW, "Row"],
    [role.ROLE_CELL, "Cell"],
    [role.ROLE_GRID_CELL, "Cell"],
    [role.ROLE_COLUMNHEADER, "ColumnHeader"],
    [role.ROLE_ROWHEADER, "RowHeader"],
    [role.ROLE_ARTICLE, "Article"],
    [role.ROLE_FORM, "Form"],
    [role.ROLE_SEPARATOR, "Separator"],
  ]);
  const landmarks = new Map([
    ["banner", "Banner"],
    ["contentinfo", "Footer"],
    ["complementary", "Complementary"],
    ["navigation", "Navigation"],
    ["main", "Main"],
  ]);
  const named = new Set([
    "Link",
    "Button",
    "Heading",
    "Tab",
    "CheckBox",
    "Radio",
    "Switch",
    "MenuItem",
    "Option",
    "RowHeader",
    "ColumnHeader",
    "Cell",
  ]);
  let service = null;
  let generation = 0;
  let counter = 0;
  let seen = new Map();
  let controls = new Map();
  let last = "";
  let refreshing = 0;
  let timer = 0;
  const observer = { observe: () => schedule(70) };

  function label(node) {
    // Sanitize the name only. Never read a control's value or its children.
    const normalized = (node.name || "")
      .slice(0, 1024)
      .toWellFormed()
      .replace(
        /[\x00-\x1f\x7f-\x9f\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/gu,
        " ",
      )
      .trim();
    if (encode.encode(normalized).length <= 1024) return normalized;
    return Array.from(normalized).slice(0, 256).join("");
  }

  // A computed name can contain a descendant textbox's current value.
  // Read the surrounding text nodes separately in that case. Bound the
  // extra walk even for a deep tree of nested named controls.
  function containerLabels() {
    const safe = new WeakMap();
    let remaining = 8192;
    function standalone(node, depth) {
      if (!node || depth > 64 || remaining-- <= 0) return false;
      if (safe.has(node)) return safe.get(node);
      const total = node.childCount;
      for (let i = 0; i < total; i++) {
        const child = node.getChildAt(i);
        if (!child) return false;
        const normal = {}, extended = {};
        child.getState(normal, extended);
        if ((normal.value & state.STATE_PROTECTED) ||
            (extended.value & state.EXT_STATE_EDITABLE) ||
            child.role === role.ROLE_ENTRY ||
            child.role === role.ROLE_PASSWORD_TEXT ||
            child.role === role.ROLE_EDITCOMBOBOX ||
            !standalone(child, depth + 1)) {
          safe.set(node, false);
          return false;
        }
      }
      safe.set(node, true);
      return true;
    }
    return (node, kind) => named.has(kind) && !standalone(node, 0) ? "" : label(node);
  }

  function project(doc, activeControls, source, initialFocus = null) {
    const readLabel = containerLabels();
    const nodes = [];
    const ids = new Map();
    const stack = [[doc, false, true]];
    const active = doc.focusedChild;
    let count = 0;
    let bytes = 0;
    let focused = false;
    let truncated = false;
    while (stack.length && count++ < 8192) {
      const [node, skipText, top] = stack.pop();
      if (!node) continue;
      const normal = {},
        extended = {};
      node.getState(normal, extended);
      const bits = normal.value;
      if (bits & state.STATE_INVISIBLE) continue;
      const kind = node.role;
      const secret = bits & state.STATE_PROTECTED;
      const editable = extended.value & state.EXT_STATE_EDITABLE;
      let mapped = byRole.get(kind);
      if (secret) mapped = "Password";
      else if (kind === role.ROLE_LANDMARK)
        mapped = landmarks.get(node.computedARIARole) || "Region";
      else if (editable && extended.value & state.EXT_STATE_MULTI_LINE)
        mapped = "Multiline";
      else if (editable && !mapped) mapped = "TextField";
      else if (mapped === "TextField" && node.computedARIARole === "searchbox")
        mapped = "Search";
      const field =
        editable ||
        secret ||
        mapped === "Password" ||
        mapped === "TextField" ||
        mapped === "Multiline" ||
        mapped === "Search";
      const name = mapped ? readLabel(node, mapped) : "";
      if (!field && mapped !== "Text") {
        const ignoreText = skipText || (!!name && named.has(mapped));
        const total = node.childCount;
        const limit = Math.min(total, 8192 - stack.length);
        if (total > limit) truncated = true;
        for (let i = limit - 1; i >= 0; --i)
          stack.push([
            node.getChildAt(i),
            ignoreText,
            top &&
              kind !== role.ROLE_INTERNAL_FRAME &&
              (node === doc || kind !== role.ROLE_DOCUMENT),
          ]);
      }
      if (
        !mapped ||
        (skipText && mapped === "Text") ||
        (!name && (mapped === "Text" || mapped === "Image"))
      )
        continue;
      const selected =
        !focused &&
        (node === active ||
          bits & state.STATE_FOCUSED ||
          (initialFocus !== null && node.uniqueID === initialFocus && top));
      const length = encode.encode(name).length;
      // Leave space for keyboard focus below a long article.
      if (!selected && (nodes.length >= 383 || bytes + length > 27 * 1024)) {
        truncated = true;
        continue;
      }
      bytes += length;
      let flags = 0;
      if (selected) {
        flags |= 1;
        focused = true;
      }
      if (bits & state.STATE_UNAVAILABLE) flags |= 2;
      if (bits & state.STATE_FOCUSABLE) flags |= 128;
      if (bits & state.STATE_MIXED) flags |= 8;
      else if (bits & state.STATE_CHECKED) flags |= 4;
      if (bits & state.STATE_SELECTED) flags |= 16;
      if (bits & state.STATE_EXPANDED) flags |= 32;
      else if (bits & state.STATE_COLLAPSED) flags |= 64;
      let level = 0;
      if (mapped === "Heading") {
        const position = {};
        node.groupPosition(position, {}, {});
        level = Math.max(0, Math.min(9, position.value || 0));
      }
      // IDs inside content processes can collide across nested documents.
      // Keep native object identity private to this window.
      const id = seen.get(node) || ++counter;
      ids.set(node, id);
      const item = { id, role: mapped, label: name, flags, level };
      if (flags & 128 && !(flags & 2))
        activeControls.set(id, { node, item, source, top });
      nodes.push(item);
    }
    seen = ids;
    return { generation, nodes, truncated: truncated || !!stack.length };
  }

  function schedule(delay) {
    if (!timer && generation && !closed) timer = setTimeout(refresh, delay);
  }

  function focusId(source) {
    return Promise.race([
      source.getActor("Mellow").sendQuery("AccessibleFocus"),
      pause(250).then(() => null),
    ]);
  }

  async function assist({ generation: token, id, activate }) {
    const target = controls.get(id);
    if (!target) return;
    const { node, item, source } = target;
    const valid = () =>
      generation &&
      token === generation &&
      !closed &&
      isVisible() &&
      controls.get(id) === target &&
      source &&
      source === browser.browsingContext?.currentWindowGlobal &&
      containerLabels()(node, item.role) === item.label;
    try {
      if (!valid()) return;
      const normal = {},
        extended = {};
      node.getState(normal, extended);
      if (
        normal.value & (state.STATE_INVISIBLE | state.STATE_UNAVAILABLE) ||
        extended.value & state.EXT_STATE_DEFUNCT ||
        !(normal.value & state.STATE_FOCUSABLE)
      )
        return;
      if (!activate) {
        node.takeFocus();
        return;
      }
      if (
        !(item.flags & 1) ||
        !["Button", "Link", "Radio", "CheckBox", "Switch"].includes(item.role)
      )
        return;
      if (
        !(normal.value & state.STATE_FOCUSED) &&
        (!target.top || (await focusId(source)) !== node.uniqueID)
      )
        return;
      if (valid() && node.actionCount > 0) node.doAction(0);
    } catch {
      // The control may disappear when it takes focus or the page navigates.
    }
  }

  async function refresh() {
    timer = 0;
    if (!generation || closed) return;
    const request = generation;
    const source = browser.browsingContext?.currentWindowGlobal;
    const revision = ++refreshing;
    const activeControls = new Map();
    let doc;
    let snapshot;
    try {
      if (isVisible() && web(browser.currentURI?.spec))
        doc = service.getAccessibleFor(browser)?.firstChild;
      if (doc && doc.role === role.ROLE_DOCUMENT) {
        snapshot = project(doc, activeControls, source);
        if (source && !snapshot.nodes.some((n) => n.flags & 1)) {
          const key = await focusId(source);
          if (
            key !== null &&
            generation === request &&
            revision === refreshing &&
            source === browser.browsingContext?.currentWindowGlobal
          ) {
            activeControls.clear();
            snapshot = project(doc, activeControls, source, key);
          }
        }
      }
    } catch {
      // Navigation can invalidate a remote accessible between two reads.
    }
    if (closed || generation !== request || revision !== refreshing) return;
    if (source !== browser.browsingContext?.currentWindowGlobal) {
      schedule(0);
      return;
    }
    if (!isVisible()) snapshot = null;
    controls = snapshot ? activeControls : new Map();
    if (!snapshot) {
      seen.clear();
      snapshot = { generation, nodes: [], truncated: false };
      if (isVisible()) schedule(300);
    }
    const next = JSON.stringify(snapshot);
    if (next !== last) {
      last = next;
      emit({ Accessibility: snapshot });
    }
  }

  function subscribe(next) {
    if (next === generation) return;
    clearTimeout(timer);
    timer = 0;
    if (service) Services.obs.removeObserver(observer, "accessible-event");
    service = null;
    generation = 0;
    seen.clear();
    controls.clear();
    last = "";
    ++refreshing;
    if (!next || closed) return;
    try {
      service = Cc["@mozilla.org/accessibilityService;1"].getService(
        Ci.nsIAccessibilityService,
      );
      Services.obs.addObserver(observer, "accessible-event");
      generation = next;
      schedule(0);
    } catch {
      service = null;
    }
  }

  window.addEventListener("unload", () => subscribe(0), { once: true });
  return {
    subscribe,
    assist,
    changed() {
      controls.clear();
      seen.clear();
      schedule(0);
    },
  };
}
