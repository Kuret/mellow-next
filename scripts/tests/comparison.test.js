const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const evaluate = new Function(
  "document",
  "probe",
  "guide",
  "return JSON.stringify((" +
    fs.readFileSync(
      path.resolve(__dirname, "../../crates/compare/src/target.js"),
      "utf8",
    ) +
    ")(document,probe,guide));",
);

function page() {
  const view = {
    innerWidth: 1000,
    innerHeight: 1000,
    getComputedStyle: () => ({ overflowY: "auto", overflowX: "auto" }),
  };
  view.top = view;
  const elements = [];
  function make(localName, id, offset = 0, attrs = {}) {
    const element = {
      localName,
      id,
      attrs,
      parentElement: elements[0] ?? null,
      previousElementSibling: null,
      textContent: id,
      scrollHeight: 100,
      clientHeight: 100,
      scrollTop: 0,
      scrollWidth: 100,
      clientWidth: 100,
      scrollLeft: 0,
      querySelector: () => null,
      getBoundingClientRect: () => ({
        left: offset,
        width: 200,
        top: 200,
        height: 200,
      }),
      matches(selector) {
        return selector.split(",").some((part) => {
          const attr = /^\[([^=\]]+)(?:=([^\]]+))?\]$/.exec(part);
          if (!attr) return part === this.localName;
          if (attr[1] === "id") return !!this.id;
          return attr[2] == null
            ? this.hasAttribute(attr[1])
            : this.getAttribute(attr[1]) === attr[2];
        });
      },
      closest(selector) {
        return this.matches(selector)
          ? this
          : this.parentElement?.closest(selector);
      },
      hasAttribute(name) {
        return name in this.attrs;
      },
      getAttribute(name) {
        return this.attrs[name] ?? null;
      },
      scrollTo(pos) {
        if ("top" in pos) this.scrollTop = pos.top;
        if ("left" in pos) this.scrollLeft = pos.left;
      },
    };
    elements.push(element);
    return element;
  }
  const body = make("body", "root");
  const doc = {
    URL: "https://preview.test/catalog?q=localonly",
    defaultView: view,
    readyState: "complete",
    activeElement: body,
    body,
    documentElement: body,
    scrollingElement: body,
    getElementById: (id) => elements.find((el) => el.id === id),
    querySelectorAll: (selector) =>
      elements.slice(1).filter((el) => el.matches(selector)),
    createTreeWalker(scroller) {
      const descendants = elements.filter((el) => {
        for (let at = el.parentElement; at; at = at.parentElement)
          if (at === scroller) return true;
        return false;
      });
      return { nextNode: () => descendants.shift() };
    },
    elementFromPoint(x, y) {
      return (
        elements.findLast((el) => {
          const r = el.getBoundingClientRect();
          return (
            x >= r.left &&
            x < r.left + r.width &&
            y >= r.top &&
            y < r.top + r.height
          );
        }) ?? body
      );
    },
  };
  function sample(purpose, expected = null, x = 0.1, y = 0.3) {
    return JSON.parse(
      evaluate(doc, {
        id: 4,
        at: { x: Math.round(65535 * x), y: Math.round(65535 * y) },
        expected,
        purpose,
      }),
    ).result;
  }
  return { make, doc, sample };
}

test("a translated button keeps its local hit point with no URL or label in the reply", () => {
  const a = page(),
    b = page();
  a.make("button", "cart").textContent = "Open shopping basket";
  b.make("button", "cart", 400).textContent = "Open shopping basket";
  const first = a.sample("Press").Ok;
  const second = b.sample("Press", first.target).Ok;
  assert.equal(first.at.x, 6554);
  assert.ok(Math.abs(second.at.x - 32768) <= 1);
  assert.deepEqual(first.target.node, second.target.node);
  assert.doesNotMatch(
    JSON.stringify(second),
    /catalog|localonly|preview|Open|cart|basket/,
  );
  b.make("div", "overlay", 400);
  assert.equal(b.sample("Press", first.target).Err, "Layout");
});

test("differing controls, pages and focus stop replay", () => {
  const a = page(),
    b = page();
  a.make("button", "ok");
  const other = b.make("button", "ok");
  const expected = a.sample("Press").Ok.target;
  other.textContent = "A different action";
  assert.equal(b.sample("Press", expected).Err, "Control");
  b.doc.activeElement = other;
  assert.equal(b.sample("Press", expected).Err, "Focus");
  b.doc.URL += "#elsewhere";
  assert.equal(b.sample("Press", expected).Err, "Page");
});

test("a press stops before it would switch matching controls in opposite directions", () => {
  for (const [type, field] of [
    ["checkbox", "checked"],
    ["checkbox", "indeterminate"],
    ["radio", "checked"],
  ]) {
    const a = page(),
      b = page();
    const pair = [a, b].map((app, index) => {
      const field = app.make("input", "option", index * 400, { type });
      Object.assign(field, { type, checked: false, indeterminate: false });
      Object.defineProperty(field, "value", {
        get() {
          throw Error("field read");
        },
      });
      return field;
    });
    const target = a.sample("Press").Ok.target;
    assert.ok(b.sample("Press", target).Ok);
    pair[1][field] = true;
    assert.equal(b.sample("Press", target).Err, "Control", type + " " + field);
    a.doc.activeElement = pair[0];
    b.doc.activeElement = pair[1];
    const focused = a.sample("Keyboard").Ok.target;
    assert.equal(b.sample("Keyboard", focused).Err, "Focus");
    pair[0][field] = true;
    assert.ok(b.sample("Keyboard", a.sample("Keyboard").Ok.target).Ok);
  }
});

test("disclosure and ARIA state are checked at the start of an action", () => {
  for (const attribute of [
    "aria-expanded",
    "aria-pressed",
    "aria-checked",
    "aria-selected",
  ]) {
    const a = page(),
      b = page();
    a.make("button", "show", 0, { [attribute]: "true" });
    b.make("button", "show", 0, { [attribute]: "false" });
    assert.equal(b.sample("Press", a.sample("Press").Ok.target).Err, "Control");
    // A prior pointer down or hover can itself change a control. Let the
    // normal checks finish an in-flight gesture and compare again on press.
    for (const purpose of ["Hover", "Drag", "Release"])
      assert.ok(b.sample(purpose, a.sample(purpose).Ok.target).Ok);
  }
  const a = page(),
    b = page();
  for (const app of [a, b]) {
    const details = app.make("details", "section");
    details.open = app === b;
    app.make("summary", "summary").parentElement = details;
  }
  assert.equal(b.sample("Press", a.sample("Press").Ok.target).Err, "Control");
});

test("a disabled fieldset changes which button can receive a press", () => {
  const a = page(),
    b = page();
  a.make("button", "ok");
  const button = b.make("button", "ok");
  const matches = button.matches.bind(button);
  button.matches = (selector) => selector === ":disabled" || matches(selector);
  assert.equal(b.sample("Press", a.sample("Press").Ok.target).Err, "Control");
});

test("neither side can direct mirrored clicks into sensitive controls", () => {
  const safe = page();
  safe.make("button", "ok");
  const expected = safe.sample("Press").Ok.target;
  for (const [tag, props] of [
    ["input", { type: "password" }],
    ["input", { type: "file" }],
    ["input", { type: "text" }],
    ["textarea", {}],
    ["frame", {}],
    ["button", { form: {}, type: "submit" }],
    ["select", {}],
    ["label", {}],
    ["div", { isContentEditable: true }],
    ["iframe", {}],
    ["a", { href: "file:///home/private", attrs: { href: "private" } }],
    ["a", { attrs: { download: "" } }],
    ["a", { target: "_blank" }],
  ]) {
    const app = page();
    const el = Object.assign(app.make(tag, "ok"), props);
    Object.defineProperty(el, "value", {
      get() {
        throw Error("field read");
      },
    });
    for (const purpose of ["Press", "Drag", "Release"]) {
      assert.equal(app.sample(purpose).Err, "Sensitive", tag);
      assert.equal(app.sample(purpose, expected).Err, "Sensitive", tag);
    }
    app.doc.activeElement = el;
    assert.equal(app.sample("Keyboard").Err, "Sensitive", tag);
  }
});

// A privacy service can render a modal in a different, empty shadow host
// in each browser. The browser hit-test only returns that outer div.
function privacyPage(id, offset = 0, shadow = true) {
  const outer = page();
  const inner = shadow ? page() : outer;
  const tree = inner.doc;
  const dialog = inner.make("div", "options", 0, {
    role: "dialog",
    "aria-modal": "true",
    "aria-label": "Privacy settings",
  });
  const button = inner.make("button", "choice", offset);
  button.textContent = "Reject all";
  button.parentElement = dialog;
  dialog.querySelectorAll = tree.querySelectorAll;
  dialog.getBoundingClientRect = () => ({
    left: 0, top: 0, width: 1000, height: 1000,
  });
  tree.activeElement = dialog;
  if (shadow) {
    const host = outer.make("div", id);
    host.shadowRoot = tree;
    tree.host = host;
    outer.doc.elementFromPoint = () => host;
    outer.doc.activeElement = host;
    host.getBoundingClientRect = () => ({ left: 0, top: 0, width: 1000, height: 0 });
    dialog.getRootNode = button.getRootNode = () => tree;
  }
  return { ...outer, inner, dialog, button, tree };
}

test("privacy choices match inside their own dialog across different layouts", () => {
  for (const shadow of [false, true]) {
    const a = privacyPage("random-one", 0, shadow);
    const b = privacyPage("random-two", 400, shadow);
    for (const purpose of ["Hover", "Press", "Release"]) {
      const source = a.sample(purpose).Ok;
      const follower = b.sample(purpose, source.target).Ok;
      assert.ok(Math.abs(follower.at.x - 32768) <= 1);
      assert.deepEqual(follower.target.node, source.target.node);
      assert.doesNotMatch(JSON.stringify(source), /random|Reject|Privacy|choice/);
    }
    b.button.textContent = "Accept all";
    assert.equal(b.sample("Press", a.sample("Press").Ok.target).Err, "Control");
    b.button.textContent = a.button.textContent;
    b.dialog.attrs["aria-label"] = "Other cookie settings";
    assert.equal(b.sample("Press", a.sample("Press").Ok.target).Err, "Focus");
    b.dialog.attrs["aria-label"] = "Privacy settings";
    b.tree.activeElement = b.button;
    assert.equal(b.sample("Press", a.sample("Press").Ok.target).Err, "Focus");
    b.tree.activeElement = b.dialog;
    b.inner.make("div", "cover", 400);
    assert.equal(b.sample("Press", a.sample("Press").Ok.target).Err, "Layout");
  }
});

test("saving preferences compares the current choices without reading form values", () => {
  const a = privacyPage("one");
  const b = privacyPage("two");
  for (const p of [a, b]) {
    const choice = p.inner.make("input", "analytics", 600, { type: "checkbox" });
    choice.parentElement = p.dialog;
    choice.checked = p === a;
    Object.defineProperty(choice, "value", {
      get() { throw Error("field read"); },
    });
  }
  const source = a.sample("Press").Ok;
  assert.equal(b.sample("Press", source.target).Err, "Control");
  b.tree.getElementById("analytics").checked = true;
  assert.ok(b.sample("Press", source.target).Ok);
});

test("the privacy exception leaves ordinary prompts, forms and ambiguous targets alone", () => {
  const source = privacyPage("one").sample("Press").Ok;
  for (const change of [
    (p) => (p.dialog.attrs.role = "alertdialog"),
    (p) => (p.dialog.attrs["aria-label"] = "Delete account?"),
    (p) => (p.dialog.attrs["aria-modal"] = "false"),
    (p) => (p.dialog.querySelector = () => ({ localName: "form" })),
    (p) => (p.tree.host.attrs.inert = ""),
    (p) => (p.button.form = {}),
    (p) => (p.button.attrs.formaction = "/send"),
    (p) => (p.button.attrs["aria-disabled"] = "true"),
    (p) => (p.button.id = ""),
    (p) => (p.button.textContent = ""),
    (p) => p.inner.make("button", "choice", 400),
  ]) {
    const b = privacyPage("two");
    change(b);
    for (const purpose of ["Press", "Release"]) {
      assert.ok(b.sample(purpose).Err, String(change));
      assert.ok(b.sample(purpose, source.target).Err, String(change));
    }
  }
  const safe = privacyPage("one");
  assert.equal(safe.sample("Keyboard").Err, "Sensitive");
  assert.equal(safe.sample("SampleField").Err, "Sensitive");
});

test("a swipe starts on the same list even when different rows are under the finger", () => {
  function list(offset, row) {
    const p = page();
    const box = p.make("section", "steps", offset);
    box.scrollHeight = 600;
    box.scrollWidth = 350;
    const label = p.make("span", row, offset);
    label.parentElement = box;
    return { ...p, box, label };
  }
  const a = list(0, ""), b = list(400, "count");
  for (const purpose of ["PanX", "PanY"]) {
    const start = a.sample(purpose).Ok;
    const follower = b.sample(purpose, start.target).Ok;
    assert.deepEqual(follower.target.node, start.target.node);
    assert.ok(Math.abs(follower.at.x / 65535 - 0.5) < 0.001);
    assert.equal(b.box.scrollTop, 0);
    assert.equal(b.box.scrollLeft, 0);
  }
  for (const purpose of ["Press", "Drag", "Release"]) {
    const start = a.sample(purpose).Ok;
    assert.equal(b.sample(purpose, start.target).Err, "Control");
  }
  const target = a.sample("PanY").Ok.target;
  b.box.id = "unrelated";
  assert.equal(b.sample("PanY", target).Err, "Control");
  b.box.id = "steps";
  b.box.scrollHeight = 100;
  assert.equal(b.sample("PanY", target).Err, "Layout");
  assert.ok(b.sample("PanX", a.sample("PanX").Ok.target).Ok);
});

test("touch scrolling never relaxes a control, frame or custom drag into a list hit", () => {
  const a = page();
  a.doc.body.scrollHeight = 1800;
  const start = a.sample("PanY").Ok.target;
  for (const [type, attrs, expected] of [
    ["input", {}, "Sensitive"],
    ["label", {}, "Sensitive"],
    ["iframe", {}, "Sensitive"],
    ["my-widget", {}, "Sensitive"],
    ["button", {}, "Control"],
    ["a", {}, "Control"],
    ["span", { onclick: "open()" }, "Control"],
    ["span", { draggable: "true" }, "Control"],
    ["div", { role: "slider" }, "Control"],
    ["canvas", {}, "Control"],
  ]) {
    const p = page();
    p.doc.body.scrollHeight = 1800;
    p.make(type, "different", 0, attrs);
    assert.equal(p.sample("PanY").Err, expected, type);
    assert.equal(p.sample("PanY", start).Err, expected, type);
  }
  const b = page();
  b.doc.body.scrollHeight = b.doc.body.scrollWidth = 1600;
  const panel = b.make("div", "panel");
  b.make("p", "").parentElement = panel;
  b.doc.defaultView.getComputedStyle = (el) => ({
    touchAction: el === panel ? "pan-x pinch-zoom" : "auto",
  });
  assert.equal(b.sample("PanY", start).Err, "Control");
  assert.ok(b.sample("PanX").Ok);
  assert.ok(b.sample("Press").Ok);
});

test("a swipe checks the mapped start and uses the visible part of a clipped scroller", () => {
  const a = page(), b = page();
  const first = a.make("div", "feed");
  const second = b.make("div", "feed", 400);
  first.scrollHeight = second.scrollHeight = 3400;
  first.getBoundingClientRect = () => ({ left: 0, top: -300, width: 200, height: 900 });
  second.getBoundingClientRect = () => ({ left: 400, top: -40, width: 200, height: 440 });
  const start = a.sample("PanY").Ok.target;
  const mapped = b.sample("PanY", start).Ok;
  assert.ok(Math.abs(mapped.at.y / 65535 - 0.2) < 0.001);
  const overlay = b.make("button", "other", 400);
  overlay.getBoundingClientRect = () => ({ left: 400, top: 180, width: 200, height: 60 });
  overlay.parentElement = second;
  assert.equal(b.sample("PanY", start).Err, "Control");
  overlay.localName = "input";
  assert.equal(b.sample("PanY", start).Err, "Sensitive");
});

test("only the matched nested scroller aligns, in either direction", () => {
  const a = page(),
    b = page();
  const left = a.make("div", "feed"),
    right = b.make("div", "feed", 400);
  left.scrollHeight = 500;
  right.scrollHeight = 900;
  left.scrollTop = 100;
  const first = a.sample("ScrollY").Ok;
  assert.equal(b.sample("ScrollY", first.target).Ok.target.offset, 0);
  assert.equal(right.scrollTop, 0);
  for (const px of [350, 50, 0]) {
    left.scrollTop = px;
    const howFar = a.sample("AlignY").Ok.target;
    assert.ok(b.sample("AlignY", howFar).Ok);
    assert.ok(Math.abs(right.scrollTop - 2 * px) < 1);
    assert.equal(b.doc.body.scrollTop, 0);
  }
  left.scrollWidth = 500;
  right.scrollWidth = 900;
  left.scrollLeft = -150;
  assert.ok(b.sample("AlignX", a.sample("AlignX").Ok.target).Ok);
  assert.ok(Math.abs(right.scrollLeft + 300) < 1);
  right.id = "other";
  assert.equal(b.sample("AlignX", a.sample("AlignX").Ok.target).Err, "Control");
});

test("a panel moving under the pointer does not hijack a page scroll", () => {
  for (const axis of ["X", "Y"]) {
    const a = page(), b = page();
    const length = axis === "Y" ? "scrollHeight" : "scrollWidth";
    const pos = axis === "Y" ? "scrollTop" : "scrollLeft";
    a.doc.body[length] = 1100;
    b.doc.body[length] = 2100;
    const before = a.sample("Scroll" + axis).Ok.target;
    const feed = a.make("div", "feed");
    const other = b.make("div", "feed");
    feed[length] = other[length] = 800;
    feed[pos] = 152;
    other[pos] = 108;
    a.doc.body[pos] = 337;
    b.doc.body[pos] = 143;
    // Measuring the old scroller must never restore its old position.
    const now = a.sample("Measure" + axis, before).Ok.target;
    assert.deepEqual(now.node, before.node);
    assert.ok(Math.abs(now.offset - 11042) < 3);
    assert.ok(b.sample("Align" + axis, now).Ok);
    assert.equal(a.doc.body[pos], 337);
    assert.ok(Math.abs(b.doc.body[pos] - 674) < 1);
    assert.equal(feed[pos], 152);
    assert.equal(other[pos], 108);
    // Initial wheel hit tests still disagree when the leader hit the
    // page and the follower would send a wheel to an inner list.
    assert.equal(b.sample("Scroll" + axis, before).Err, "Layout");
    b.make("iframe", "map");
    b.doc.body[pos] = 10;
    assert.equal(b.sample("Align" + axis, now).Err, "Sensitive");
    assert.equal(b.doc.body[pos], 10);
  }
});

test("a scroll measurement can follow an ancestor but never a sibling", () => {
  const { doc, make, sample } = page();
  const outer = make("section", "outer");
  outer.scrollHeight = 1200;
  const before = sample("ScrollY").Ok.target;
  const inner = make("aside", "panel");
  inner.scrollHeight = 1100;
  inner.parentElement = outer;
  outer.scrollTop = 550;
  const measured = sample("MeasureY", before).Ok.target;
  assert.deepEqual(measured.node, before.node);
  assert.equal(measured.offset, 16384);
  assert.equal(outer.scrollTop, 550);
  assert.equal(inner.scrollTop, 0);
  inner.parentElement = doc.body;
  assert.notDeepEqual(sample("MeasureY", before).Ok.target.node, before.node);
  assert.equal(sample("AlignY", before).Err, "Layout");
  assert.equal(outer.scrollTop, 550);
  assert.equal(inner.scrollTop, 0);
});

test("a wheel can follow the scroll parent only after it moves at a list edge", () => {
  for (const [axis, sign] of [["Y", 1], ["X", -1]]) {
    const { doc, make, sample } = page();
    const length = axis === "Y" ? "scrollHeight" : "scrollWidth";
    const pos = axis === "Y" ? "scrollTop" : "scrollLeft";
    doc.body[length] = 2200;
    const parent = make("section", "panel");
    parent[length] = 1100;
    const list = make("div", "feed");
    list.parentElement = parent;
    list[length] = 700;
    const before = () => sample("Scroll" + axis).Ok.target;
    const measure = (from) => sample("Measure" + axis, from).Ok.target;
    list[pos] = sign * 300;
    assert.equal(before().outer, undefined);
    list[pos] = sign * 600;
    const end = before();
    assert.equal(end.outer.offset, 0);
    assert.deepEqual(measure(end).node, end.node);
    parent[pos] = 500 * sign;
    const chained = measure(end);
    assert.deepEqual(chained.node, end.outer.node);
    assert.ok(Math.abs(chained.offset - 16384 * sign) <= 1);
    // A follower adjusts the panel, leaving the list and page untouched.
    parent[pos] = 75 * sign;
    assert.ok(sample("Align" + axis, chained).Ok);
    assert.ok(Math.abs(parent[pos] - 500 * sign) < 1);
    assert.equal(list[pos], sign * 600);
    assert.equal(doc.body[pos], 0);
    // The list itself moved. Don't pin the panel to an unrelated change.
    list[pos] = sign * 405;
    assert.deepEqual(measure(end).node, end.node);
    list[pos] = 0;
    assert.ok(before().outer);
    for (const behavior of ["none", "contain"]) {
      doc.defaultView.getComputedStyle = () => ({
        overflowX: "auto", overflowY: "auto",
        ["overscrollBehavior" + axis]: behavior,
      });
      assert.equal(before().outer, undefined);
    }
  }
});

test("a list can move clear of the pointer while its page is scrolling", () => {
  const { doc, make, sample } = page();
  doc.body.scrollHeight = 2100;
  const list = make("div", "feed");
  list.scrollHeight = 500;
  list.scrollTop = 400;
  const hit = sample("ScrollY").Ok.target;
  assert.ok(hit.outer);
  doc.body.scrollTop = 280;
  list.getBoundingClientRect = () => ({ top: -300, left: 0, width: 200, height: 200 });
  const result = sample("MeasureY", hit).Ok.target;
  assert.deepEqual(result.node, hit.outer.node);
  assert.ok(Math.abs(result.offset - 4587) < 1);
  assert.equal(doc.body.scrollTop, 280);
  assert.equal(list.scrollTop, 400);
});

test("a rounded end in a short list still reaches the final row in a long one", () => {
  const a = page(),
    b = page();
  const short = a.make("ol", "stops"),
    long = b.make("ol", "stops");
  Object.assign(short, { clientHeight: 198, scrollHeight: 323, scrollTop: 124 });
  long.scrollHeight = 40100;
  assert.equal(a.sample("AlignY").Ok.target.offset, 32767);
  assert.ok(b.sample("AlignY", a.sample("AlignY").Ok.target).Ok);
  assert.equal(long.scrollTop, 40000);
  short.scrollTop = 123.9;
  assert.ok(a.sample("ScrollY").Ok.target.offset < 32767);
  Object.assign(short, { scrollWidth: 225, scrollLeft: -124.4 });
  assert.equal(a.sample("ScrollX").Ok.target.offset, -32767);
  short.scrollLeft = -62.5;
  assert.equal(a.sample("ScrollX").Ok.target.offset, -16383);
  // One pixel of ambiguous rounding must not erase a short, real range.
  Object.assign(short, { scrollWidth: 102, scrollLeft: 1 });
  assert.equal(a.sample("ScrollX").Ok.target.offset, 16384);
  short.scrollLeft = 0;
  assert.equal(a.sample("ScrollX").Ok.target.offset, 0);
});

test("refuse a stale document, internal page or subframe", () => {
  const a = page();
  a.doc.readyState = "loading";
  assert.equal(a.sample("Hover").Err, "Page");
  a.doc.readyState = "complete";
  a.doc.defaultView.top = {};
  assert.equal(a.sample("Hover").Err, "Page");
  a.doc.defaultView.top = a.doc.defaultView;
  a.doc.URL = "about:blank";
  assert.equal(a.sample("Hover").Err, "Page");
});
test("a wrapped slider is safe only when directly hit and correctly labeled", () => {
  const app = page();
  const label = app.make("label", "level");
  const slider = app.make("input", "light", 0, { type: "range" });
  slider.type = "range";
  slider.parentElement = label;
  assert.equal(app.sample("Press").Err, "Sensitive");
  label.control = slider;
  const target = app.sample("Press").Ok.target;
  assert.ok(app.sample("Drag", target).Ok);
  assert.ok(app.sample("Release", target).Ok);
  app.doc.elementFromPoint = () => label;
  assert.equal(app.sample("Press").Err, "Sensitive");
  app.doc.elementFromPoint = () => slider;
  slider.type = "file";
  assert.equal(app.sample("Press").Err, "Sensitive");
});
test("a hover stays in the visible part of a long nested list", () => {
  function list(height) {
    const app = page();
    const box = app.make("div", "feed");
    box.clientHeight = 200;
    box.scrollHeight = height;
    const items = app.make("div", "items");
    items.parentElement = box;
    items.getBoundingClientRect = () => ({
      left: 0,
      top: 200 - box.scrollTop,
      width: 200,
      height,
    });
    const hit = app.doc.elementFromPoint;
    app.doc.elementFromPoint = (x, y) => {
      const result = hit(x, y);
      if (result === items && (y < 200 || y >= 400)) return app.doc.body;
      return result;
    };
    return { ...app, box };
  }
  const short = list(1200);
  const tall = list(2200);
  for (const fraction of [0, 0.6, 1]) {
    short.box.scrollTop = fraction * 1000;
    tall.box.scrollTop = fraction * 2000;
    const first = short.sample("Hover", null, 0.1, 0.35).Ok;
    const second = tall.sample("Hover", first.target, 0.1, 0.35).Ok;
    assert.ok(second);
    assert.ok(Math.abs(second.at.y - first.at.y) <= 1);
    const reverse = short.sample("Hover", second.target, 0.1, 0.35).Ok;
    assert.ok(Math.abs(reverse.at.y - first.at.y) <= 1);
  }
  short.box.scrollTop = tall.box.scrollTop = 0;
  // A press on an item whose mapped location is offscreen still stops.
  for (const purpose of ["Press", "Drag", "Release"]) {
    const expected = short.sample(purpose, null, 0.1, 0.35).Ok.target;
    assert.equal(tall.sample(purpose, expected, 0.1, 0.35).Err, "Layout");
  }
  const expected = short.sample("Hover", null, 0.1, 0.35).Ok.target;
  tall.make("div", "overlay");
  assert.equal(tall.sample("Hover", expected, 0.1, 0.35).Err, "Layout");
});
test("a classic scrollbar never shifts a press onto a neighboring control", () => {
  const app = page();
  const view = app.doc.defaultView;
  view.visualViewport = { width: 950, height: 950, scale: 1 };
  app.make("button", "safe", 610);
  const input = app.make("input", "private", 810);
  input.type = "password";
  assert.equal(app.sample("Press", null, 0.825).Err, "Sensitive");
  assert.equal(app.sample("Press", null, 0.98).Err, "Layout");
  assert.equal(app.sample("Press", null, 0.15, 0.96).Err, "Layout");
  const lead = page();
  lead.make("button", "safe", 0);
  const target = lead.sample("Press").Ok.target;
  const peer = app.sample("Press", target).Ok;
  assert.ok(Math.abs(peer.at.x / 65535 - 0.71) < 0.001);
  assert.ok(Math.abs(peer.at.y / 65535 - 0.3) < 0.001);
});

test("pinching a page still maps into the smaller visible area", () => {
  const app = page();
  const view = app.doc.defaultView;
  view.visualViewport = { width: 500, height: 500, scale: 2 };
  app.make("input", "private", 360).type = "password";
  assert.equal(app.sample("Press", null, 0.85, 0.6).Err, "Sensitive");
  Object.assign(view.visualViewport, { offsetLeft: 200, offsetTop: 140 });
  assert.equal(app.sample("Press", null, 0.44, 0.3).Err, "Sensitive");
});
test("viewport reports the layout size without a hit test", () => {
  const { doc } = page();
  doc.defaultView.visualViewport = { width: 580, height: 314, scale: 1 };
  doc.defaultView.innerWidth = 609.6;
  doc.defaultView.innerHeight = 344.3;
  doc.elementFromPoint = () => { throw Error("unexpected hit test"); };
  const measure = () => JSON.parse(evaluate(doc, { id: 8, purpose: "Viewport" }));
  assert.deepEqual(measure(), { id: 8, viewport: { width: 610, height: 344 } });
  doc.defaultView.innerWidth = 65536;
  assert.deepEqual(measure(), { id: 8, result: { Err: "Layout" } });
  doc.readyState = "loading";
  assert.deepEqual(measure(), { id: 8, result: { Err: "Page" } });
});

test("the native guide only matches the same run of the bundled page", () => {
  const { doc, make } = page();
  const probe = { id: 8, purpose: "Viewport", guidePort: 9922 };
  const measure = (guide) => JSON.parse(evaluate(doc, probe, guide));
  assert.equal(measure(9922).result.Err, "Page");
  doc.URL = "about:srcdoc";
  for (const invalid of [undefined, true, "9922", 0, 80, 9922.5, 65536]) {
    assert.equal(measure(invalid).result.Err, "Page");
  }
  assert.equal(measure(9922).viewport.width, 1000);

  const peer = page();
  peer.doc.URL = "http://127.0.0.1:9922/case/guide";
  make("button", "walk");
  peer.make("button", "walk");
  const press = (port) =>
    JSON.parse(
      evaluate(doc, {
        id: 9,
        purpose: "Press",
        at: { x: 6554, y: 19661 },
        expected: peer.sample("Press").Ok.target,
      }, port),
    ).result;
  assert.ok(press(9922).Ok);
  assert.equal(press(9923).Err, "Page");
  peer.doc.URL += "#part";
  assert.equal(press(9922).Err, "Page");

  doc.URL = "about:blank";
  assert.equal(measure(9922).result.Err, "Page");
  doc.URL = "about:srcdoc";
  doc.defaultView.top = {};
  assert.equal(measure(9922).result.Err, "Page");
});

test("each axis aligns its own nested scroller without moving the page", () => {
  const { doc, make, sample } = page();
  const panel = make("section", "vertical");
  const carousel = make("div", "horizontal");
  carousel.parentElement = panel;
  const label = make("span", "label");
  label.parentElement = carousel;
  panel.scrollHeight = carousel.scrollWidth = 900;
  label.scrollHeight = 600;
  doc.defaultView.getComputedStyle = (el) => ({
    overflowX: "auto",
    overflowY: el === label ? "hidden" : "scroll",
  });
  const move = (axis) => {
    const target = sample(axis).Ok.target;
    return sample(axis, { ...target, offset: 32767 });
  };
  assert.ok(move("AlignY").Ok);
  assert.equal(panel.scrollTop, 800);
  assert.equal(label.scrollTop, 0);
  assert.equal(carousel.scrollLeft, 0);
  assert.ok(move("AlignX").Ok);
  assert.equal(panel.scrollTop, 800);
  assert.equal(carousel.scrollLeft, 800);
  assert.equal(doc.body.scrollTop, 0);
  assert.equal(doc.body.scrollLeft, 0);
});

function samplePage(offset = 0, tag = "input") {
  const { make, doc, sample } = page();
  const field = make(tag, "search", offset);
  const events = [];
  doc.defaultView.InputEvent = class {
    constructor(type, data) {
      this.type = type;
      Object.assign(this, data);
    }
  };
  Object.assign(field, {
    type: tag === "input" ? "search" : "textarea",
    value: "",
    isConnected: true,
    maxLength: -1,
    setRangeText(data, start, end, select) {
      assert.equal(this.value, "");
      assert.deepEqual([start, end, select], [0, 0, "end"]);
      this.value = data;
    },
    dispatchEvent(e) {
      events.push([e.type, e.inputType, e.data, e.bubbles, e.cancelable]);
      return true;
    },
  });
  return { make, doc, sample, field, events };
}

test("a sample uses matching empty fields, never ordinary click delivery or page text", () => {
  for (const tag of ["input", "textarea"]) {
    const a = samplePage(0, tag);
    const b = samplePage(400, tag);
    for (const p of [a, b]) {
      assert.equal(
        p.sample("Press", null, p === a ? 0.1 : 0.5).Err,
        "Sensitive",
      );
      assert.equal(p.sample("InsertSample").Err, "Interrupted");
    }
    const source = a.sample("SampleField").Ok;
    const mapped = b.sample("SampleField", source.target).Ok;
    assert.ok(Math.abs(mapped.at.x - 32768) <= 1);
    for (const [pane, hit] of [
      [a, source],
      [b, mapped],
    ]) {
      const insert = () =>
        pane.sample(
          "InsertSample",
          hit.target,
          hit.at.x / 65535,
          hit.at.y / 65535,
        );
      assert.deepEqual(pane.events, []);
      assert.equal(pane.field.value, "");
      const answer = insert();
      assert.ok(answer.Ok);
      assert.doesNotMatch(JSON.stringify(answer), /Café|search|catalog/);
      assert.equal(pane.field.value, "Café 42");
      assert.equal(insert().Err, "Sensitive");
      assert.deepEqual(pane.events, [
        ["beforeinput", "insertText", "Café 42", true, true],
        ["input", "insertText", "Café 42", true, false],
      ]);
    }
  }
});

test("sample text leaves sensitive, populated, masked and submitted fields alone", () => {
  for (const change of [
    (f) => (f.type = "password"),
    (f) => (f.type = "email"),
    (f) => (f.type = "file"),
    (f) => (f.type = "number"),
    (f) => (f.value = "private"),
    (f) => (f.readOnly = true),
    (f) => (f.disabled = true),
    (f) => (f.isConnected = false),
    (f) => (f.maxLength = 6),
    (f) => (f.form = {}),
    (f) => (f.attrs.form = "profile"),
    (f) => (f.attrs.autocomplete = "current-password"),
    (f) => (f.attrs.autocomplete = "one-time-code"),
    (f) => (f.attrs.autocomplete = "cc-number"),
    (f) => (f.attrs.inputmode = "numeric"),
    (f) => (f.attrs.name = "password"),
    (f) => (f.attrs.name = "otp"),
    (f) => (f.attrs.name = "PIN"),
    (f) => (f.attrs["aria-label"] = "One time code"),
    (f) => (f.attrs["aria-disabled"] = "true"),
    (f) => (f.parentElement.localName = "form"),
    (f) => (f.parentElement.localName = "dialog"),
    (f) => (f.parentElement.shadowRoot = {}),
    (f, doc) => (doc.defaultView.getComputedStyle = () => ({ opacity: "0" })),
    (f, doc) =>
      (doc.defaultView.getComputedStyle = () => ({
        webkitTextSecurity: "disc",
      })),
  ]) {
    const p = samplePage();
    const check = p.sample("SampleField").Ok;
    change(p.field, p.doc);
    assert.equal(p.sample("SampleField").Err, "Sensitive", String(change));
    const reply = p.sample("InsertSample", check.target);
    assert.ok(reply.Err);
    assert.doesNotMatch(JSON.stringify(reply), /private/);
    assert.deepEqual(p.events, []);
  }
});

test("nothing is inserted after a cancelled event or last-moment change", () => {
  for (const mutate of [
    () => false,
    ({ field }) => (field.value = "user input"),
    ({ field }) => (field.readOnly = true),
    ({ field }) => (field.type = "password"),
    ({ field }) => (field.id = "different"),
    ({ doc }) => (doc.URL = "https://preview.test/other"),
    ({ doc }) => (doc.activeElement = null),
    ({ make }) => make("div", "cover"),
  ]) {
    const p = samplePage();
    const checked = p.sample("SampleField").Ok;
    let fired = 0;
    p.field.dispatchEvent = (e) => {
      assert.equal(e.type, "beforeinput");
      ++fired;
      return mutate(p);
    };
    assert.ok(p.sample("InsertSample", checked.target).Err);
    assert.equal(fired, 1);
    assert.notEqual(p.field.value, "Café 42");
  }
});
function itinerary(axis, offset, length, start, span) {
  const view = page();
  const region = view.make("div", "departures");
  const row = view.make("li", "item-" + span, 0, {
    "data-testid": "eastbound-train",
  });
  row.parentElement = region;
  const vertical = axis === "Y";
  const pos = vertical ? "scrollTop" : "scrollLeft";
  region.clientHeight = region.clientWidth = 200;
  region[vertical ? "scrollHeight" : "scrollWidth"] = length + 200;
  region[pos] = offset;
  row.getBoundingClientRect = () => ({
    top: vertical ? 200 + start - region[pos] : 200,
    left: vertical ? 0 : start - region[pos],
    height: vertical ? span : 200,
    width: vertical ? 200 : span,
  });
  const align = (expected) => view.sample("Align" + axis, expected).Ok.target;
  return { ...view, region, row, pos, align };
}

test("a named row follows the same point in view even with unequal spacing", () => {
  for (const axis of ["X", "Y"]) {
    const lead = itinerary(axis, 220, 400, 300, 80);
    const peer = itinerary(axis, 70, 800, 630, 120);
    const before = lead.sample("Scroll" + axis).Ok.target;
    assert.equal(before.anchor, undefined);
    const target = lead.align();
    assert.equal(target.anchor.item, 16384);
    assert.equal(target.anchor.viewport, 32768);
    assert.doesNotMatch(JSON.stringify(target), /eastbound|item-|train/);
    peer.align(target);
    assert.ok(Math.abs(peer.region[peer.pos] - 560) < 0.1);
    // A second settling pass must not move either region a second time.
    lead.align(peer.align());
    assert.ok(Math.abs(lead.region[lead.pos] - 220) < 0.1);
    assert.equal(peer.doc.body[peer.pos], 0);
  }
});

test("a gap at the center can use a row in the upper quarter", () => {
  const lead = itinerary("Y", 230, 400, 260, 40);
  const peer = itinerary("Y", 50, 800, 400, 80);
  const target = lead.align();
  assert.equal(target.anchor.viewport, 16384);
  peer.align(target);
  assert.ok(Math.abs(peer.region.scrollTop - 390) < 0.1);
});

test("ambiguous, transformed or missing rows use proportional scrolling", () => {
  const target = itinerary("Y", 220, 400, 300, 80).align();
  for (const alter of [
    ({ row }) => delete row.attrs["data-testid"],
    ({ row }) => (row.localName = "input"),
    ({ row, make, region }) => {
      const copy = make("li", "copy", 0, row.attrs);
      copy.parentElement = region;
    },
    ({ doc }) => (doc.createTreeWalker = undefined),
    ({ doc }) => (doc.defaultView.getComputedStyle = () => ({
      overflowY: "auto", position: "sticky",
    })),
    ({ doc }) => (doc.defaultView.getComputedStyle = () => ({
      overflowY: "auto", transform: "matrix(1,0,0,2,0,0)",
    })),
    ({ make, region }) => {
      for (let i = 0; i < 1025; i++)
        make("span", "", 0).parentElement = region;
    },
  ]) {
    const peer = itinerary("Y", 70, 800, 630, 120);
    alter(peer);
    peer.align(target);
    assert.ok(Math.abs(peer.region.scrollTop - 440) < 0.1);
  }
});

test("the top and bottom take priority over named rows", () => {
  for (const end of [0, 400]) {
    const source = itinerary("Y", end, 400, end + 50, 100);
    const peer = itinerary("Y", 100, 800, 510, 100);
    const target = source.align();
    assert.equal(target.anchor, undefined);
    peer.align(target);
    assert.equal(peer.region.scrollTop, end * 2);
  }
});

// Unnamed blocks in normal flow below y=200. A renderer that wraps the
// same text onto more lines has a taller block and moves every later one.
function flow(heights, { tag = "p", gap = 0 } = {}) {
  const app = page();
  const last = new Map();
  function add(parent, localName, rect, attrs) {
    const el = app.make(localName, "", 0, attrs);
    const previous = last.get(parent) ?? null;
    el.parentElement = parent;
    el.previousElementSibling = previous;
    if (previous) previous.nextElementSibling = el;
    last.set(parent, el);
    el.getBoundingClientRect = () => rect;
    return el;
  }
  const total = heights.reduce((sum, height) => sum + height + gap, 0);
  const column = add(app.doc.body, "div", {
    left: 0, top: 200, width: 200, height: total,
  });
  let top = 200;
  const rows = heights.map((height, index) => {
    const row = add(column, tag, { left: 0, top, width: 200, height });
    row.textContent = "Private paragraph " + index;
    top += height + gap;
    return row;
  });
  const hover = (expected, y) => app.sample("Hover", expected, 0.1, y);
  return { ...app, add, column, rows, hover };
}

test("a hover follows an unnamed paragraph that wrapping moved a row away", () => {
  const lead = flow([40, 40, 40, 40]);
  const peer = flow([80, 40, 60, 40]);
  const first = lead.hover(null, 0.29).Ok;
  assert.ok(Math.abs(first.target.within.y / 65535 - 0.25) < 0.001);
  // The same screen point is one paragraph earlier in the taller layout.
  assert.notDeepEqual(peer.hover(null, 0.29).Ok.target.node, first.target.node);
  const second = peer.hover(first.target, 0.29).Ok;
  assert.deepEqual(second.target.node, first.target.node);
  assert.ok(Math.abs(second.at.y / 65535 - 0.335) < 0.001);
  assert.equal(second.at.x, first.at.x);
  assert.doesNotMatch(JSON.stringify(second), /Private|paragraph/);
  const back = lead.hover(peer.hover(null, 0.35).Ok.target, 0.35).Ok;
  assert.ok(Math.abs(back.at.y / 65535 - 0.3) < 0.001);
  // Presses and drags keep stopping when the point lands elsewhere.
  for (const purpose of ["Press", "Drag", "Release"]) {
    const expected = lead.sample(purpose, null, 0.1, 0.29).Ok.target;
    assert.equal(peer.sample(purpose, expected, 0.1, 0.29).Err, "Control");
  }
});

test("a hover finds the same part of a list row or a paragraph past a margin", () => {
  function list(heights) {
    const app = flow(heights, { tag: "li" });
    for (const row of app.rows) {
      const { top, height } = row.getBoundingClientRect();
      for (const half of [0, 1])
        app.add(row, "span", {
          left: 0, top: top + (half * height) / 2, width: 200, height: height / 2,
        });
    }
    return app;
  }
  const lead = list([40, 40, 40, 40]);
  const peer = list([80, 40, 60, 40]);
  // The title of the third row. The peer has the second row's details there.
  const title = lead.hover(null, 0.285).Ok;
  assert.ok(Math.abs(title.target.within.y / 65535 - 0.25) < 0.001);
  const mapped = peer.hover(title.target, 0.285).Ok;
  assert.deepEqual(mapped.target.node, title.target.node);
  assert.ok(Math.abs(mapped.at.y / 65535 - 0.3275) < 0.001);

  const tight = flow([40, 40, 40]);
  const spaced = flow([40, 40, 40], { gap: 20 });
  const row = tight.hover(null, 0.25).Ok;
  // The peer has the margin between its first two paragraphs there.
  assert.notDeepEqual(spaced.hover(null, 0.25).Ok.target.node, row.target.node);
  const moved = spaced.hover(row.target, 0.25).Ok;
  assert.deepEqual(moved.target.node, row.target.node);
  assert.ok(Math.abs(moved.at.y / 65535 - 0.27) < 0.001);
});

test("a moved paragraph must still be the same, close, visible and uncovered", () => {
  const lead = flow([40, 40, 40, 40]);
  const third = lead.hover(null, 0.29).Ok.target;
  const fourth = lead.hover(null, 0.33).Ok.target;
  // No such paragraph, or a different kind of block in its place.
  assert.equal(flow([120, 40, 40]).hover(fourth, 0.33).Err, "Control");
  const quoted = flow([80, 40, 60, 40]);
  quoted.rows[2].localName = "blockquote";
  assert.equal(quoted.hover(third, 0.29).Err, "Control");
  // Below the visible page.
  assert.equal(flow([80, 760, 60]).hover(third, 0.29).Err, "Layout");
  // Under a banner. An inline element at the mapped point isn't it either.
  const covered = flow([80, 40, 60, 40]);
  covered.make("div", "banner").getBoundingClientRect = () => ({
    left: 0, top: 320, width: 200, height: 60,
  });
  assert.equal(covered.hover(third, 0.29).Err, "Layout");
  const inline = flow([80, 40, 60, 40]);
  const phrase = inline.add(inline.rows[2], "em", {
    left: 80, top: 320, width: 60, height: 30,
  });
  assert.equal(inline.hover(third, 0.29).Err, "Layout");
  phrase.getBoundingClientRect = () => ({
    left: 80, top: 350, width: 60, height: 30,
  });
  assert.ok(inline.hover(third, 0.29).Ok);
  // More rows away than the search covers.
  const long = flow(Array(12).fill(40));
  const far = flow([600, ...Array(11).fill(40)]);
  const eleventh = long.hover(null, 0.61).Ok.target;
  assert.equal(far.hover(eleventh, 0.61).Err, "Control");
  assert.ok(flow([200, ...Array(11).fill(40)]).hover(eleventh, 0.61).Ok);
});

test("a hover reaches a link that wraps onto a second line", () => {
  function link(fragments) {
    const app = flow([40]);
    const edges = (side, size, pick) =>
      pick(...fragments.map((r) => r[side] + (size ? r[size] : 0)));
    const left = edges("left", null, Math.min);
    const top = edges("top", null, Math.min);
    const a = app.add(app.rows[0], "a", {
      left,
      top,
      width: edges("left", "width", Math.max) - left,
      height: edges("top", "height", Math.max) - top,
    });
    a.getClientRects = () => fragments;
    const hit = app.doc.elementFromPoint;
    app.doc.elementFromPoint = (x, y) => {
      const result = hit(x, y);
      const inside = fragments.some(
        (r) =>
          x >= r.left && x < r.left + r.width && y >= r.top && y < r.top + r.height,
      );
      return result === a && !inside ? app.rows[0] : result;
    };
    return app;
  }
  const one = [{ left: 0, top: 200, width: 100, height: 20 }];
  const two = [
    { left: 140, top: 200, width: 60, height: 20 },
    { left: 0, top: 220, width: 40, height: 20 },
  ];
  const lead = link(one);
  const peer = link(two);
  for (const [x, at] of [
    [0.05, 0.19],
    [0.065, 0.005],
  ]) {
    const source = lead.sample("Hover", null, x, 0.21).Ok;
    const mapped = peer.sample("Hover", source.target, x, 0.21).Ok;
    assert.deepEqual(mapped.target.node, source.target.node);
    assert.ok(Math.abs(mapped.at.x / 65535 - at) < 0.001);
    assert.ok(Math.abs(mapped.at.y / 65535 - (at > 0.1 ? 0.21 : 0.23)) < 0.001);
    // The other direction never needed the line boxes.
    assert.ok(lead.sample("Hover", mapped.target, x, 0.21).Ok);
  }
  // Only a hover moves along the link. A press keeps its bounding box.
  for (const purpose of ["Press", "Drag", "Release"]) {
    const expected = lead.sample(purpose, null, 0.05, 0.21).Ok.target;
    assert.equal(peer.sample(purpose, expected, 0.05, 0.21).Err, "Layout");
  }
  const expected = lead.sample("Hover", null, 0.05, 0.21).Ok.target;
  const cover = (app) =>
    (app.make("div", "banner").getBoundingClientRect = () => ({
      left: 140, top: 200, width: 60, height: 20,
    }));
  cover(peer);
  assert.equal(peer.sample("Hover", expected, 0.05, 0.21).Err, "Layout");
  // A covered first line never moves the pointer to the visible second one.
  const same = link(two);
  const upper = same.sample("Hover", null, 0.17, 0.21).Ok.target;
  assert.ok(link(two).sample("Hover", upper, 0.17, 0.21).Ok);
  cover(same);
  assert.equal(same.sample("Hover", upper, 0.17, 0.21).Err, "Layout");
});
