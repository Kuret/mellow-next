// Ladybird has no world of its own for scripts, so its helper describes a
// control in Rust, from the browser's list of nodes. This keeps a record of
// how target.js describes the same pages. The Rust test reads that record.
// Run with UPDATE=1 to write it again after a change to the rules.
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { at, h, page } = require("./comparison-page.js");
const file = path.resolve(__dirname, "../../crates/compare/tests/data/described.json");

// [tag, attributes, ...children]. Names with # are not attributes: where it
// is, what it holds, its open or closed shadow tree, and the one to describe.
function build(node, marked) {
  if (typeof node === "string") return node;
  const [tag, all = {}, ...children] = node;
  const attrs = Object.fromEntries(Object.entries(all).filter(([name]) => name[0] !== "#"));
  const el = h(tag, attrs, ...children.map((child) => build(child, marked)));
  at(all["#box"] ?? (tag === "iframe" || tag.includes("-") ? [0, 200, 200, 40] : [0, 100, 300, 300]), el);
  if (all["#target"]) marked.push(at([0, 0, 40, 40], el));
  if (/^(?:input|textarea)$/.test(tag)) el.value = all["#value"] ?? attrs.value ?? "";
  if (all["#on"]) el.checked = true;
  if (attrs.maxlength) el.maxLength = Number(attrs.maxlength);
  if (tag === "select") {
    el.options = el.children;
    el.selectedIndex = all["#chosen"] ?? el.children.length - 1;
  }
  if (all["#shadow"]) el.attachShadow(...all["#shadow"].map((child) => build(child, marked)));
  return el;
}

const go = (attrs = {}, text = "Continue") => ["button", { "#target": 1, ...attrs }, text];
const input = (attrs) => ["input", attrs];
const pages = [];
const add = (...children) => pages.push({ children });

// What is around it, in every kind of place.
for (const around of [
  ["Beta"],
  ["Order 12", ["b", {}, "x ".repeat(300)]],
  [["img", { alt: "Beta", src: "/a.png?w=90&id=3" }]],
  [["img", { src: "data:," }], "A picture that comes later, maybe"],
  [["img", { "data-src": "/late.png", src: "data:," }]],
  [["i", { style: "background: url('/b.png')" }], "Item"],
  ["Item", input({ "aria-label": "Title", value: "a", "#value": "Beta" })],
  ["Item", input({ value: "Beta" })],
  ["Item", input({ type: "hidden", value: "51" }), input({ type: "hidden", value: "t0k3n" })],
  ["Item", input({ type: "checkbox", "#on": 1 }), input({ type: "radio" })],
  ["Item", ["select", { "aria-label": "Size", "#chosen": 1 }, ["option", {}, "S"], ["option", {}, "L"]]],
  ["Item", ["textarea", { "aria-label": "Note", placeholder: "Type", "#value": "Fine" }]],
  ["Item", ["div", { contenteditable: "", "aria-label": "Reply" }, "Hello ", ["b", {}, "you"]]],
  ["Item", ["a", { href: "/o/1?s=abc&id=4&utm_source=z#top" }, "View"]],
  [["div", { "aria-label": "Delta" }], ["script", {}, "no()"], ["p", { hidden: "" }, "Not shown"]],
  [["my-name", { "#shadow": [["b", {}, "Inside"]] }, "outside"]],
  [input({ type: "submit", value: "Save" }), input({ type: "password" }), input({ placeholder: "City" })],
])
  for (const place of [
    (...c) => [["div", {}, ...c]],
    (...c) => [["ul", {}, ["li", {}, ...c], ["li", {}, "Gamma", ["button", {}, "Continue"]]]],
    (...c) => [["h2", {}, "Step 2"], ["form", {}, ["div", {}, ...c]], ["h2", {}, "Later"]],
    (...c) => [["div", { role: "dialog", "aria-label": "Choose" }, ["h3", {}, "One of these"], ...c]],
  ])
    add(["main", {}, ...place(...around, go())]);

// What makes a button wait, and what doesn't.
for (const risk of [
  input({ type: "password" }), input({ name: "txtPass" }), input({ "aria-label": "Card number" }),
  input({ placeholder: "Enter the code we sent you" }), ["select", { name: "exp_month" }],
  ["iframe", { title: "Secure card frame", src: "https://js.test/v3" }],
  ["iframe", { src: "https://js.stripe.com/v3" }], ["iframe", { src: "https://x.test/f" }],
  ["iframe", { src: "https://x.test/ad", "#box": [0, 200, 728, 90] }],
  ["iframe", { src: "/own" }], ["my-field", { "#closed": 1 }],
  input({ type: "search" }), input({ type: "email", name: "email" }), input({ type: "checkbox" }),
])
  for (const put of [
    (r) => [["form", {}, r, go()]],
    (r) => [["section", {}, ["div", {}, r], ["div", {}, input({ type: "checkbox" }), go()]]],
    (r) => [["div", {}, ["form", {}, r], go()]],
    (r) => [["header", {}, input({ type: "search" }), ["a", { href: "/in" }, "Sign in"]], ["main", {}, r, ["p", {}, go()]]],
    (r) => [r, ["div", { id: "cookie-banner" }, "We use cookies", go()]],
  ])
    add(...put(risk));
for (const text of ["Pay € 12", "Place order", "Order", "Orders", "Bevestigen", "Zapłać", "Войти", "購入する", "Confirm", "Search", "Giriş yap"])
  add(["main", {}, "Visa 1234", go({}, text)], ["div", { role: "button", "#target": 1 }, text]);

// What a field is, by each of its names.
for (const name of [
  "password", "wp-pass", "cc", "exp", "Recovery code", "Kodeord", "Şifre", "API key", "compass", "zipcode",
  "promo-code", "Kortingscode", "field1", "month", "q", "city", "电话", "验证码", "input_2", "First name",
])
  for (const field of [
    ["input", { name, "#target": 1 }], ["select", { "aria-label": name, "#target": 1 }],
    ["textarea", { placeholder: name, "#target": 1 }],
  ])
    add(["div", {}, field]);
for (const attrs of [{ autocomplete: "cc-csc" }, { autocomplete: "tel" }, { type: "search" }, { type: "range" }, { maxlength: "1", name: "a" }, {}])
  add(["div", {}, input({ ...attrs, "#target": 1 })]);

// Fields that don't show, such as the switches on a closed tab of a dialog.
for (const gone of [input({ type: "checkbox", "#on": 1, "#box": [0, 0, 0, 0] }), input({ "aria-label": "Note", "#value": "x", "#box": [0, 0, 0, 0] })])
  add(["div", {}, ["div", {}, gone], ["p", {}, "We and our partners use cookies"], ["div", {}, go()]], ["form", {}, gone, go()]);

// Names and addresses of the control itself.
for (const href of ["#next", "#/inbox", "/", "/?a=1", "?", "/next#a", "javascript:go()"])
  add(["form", {}, input({ "aria-label": "City", "#value": "Delft" }), ["a", { href, "#target": 1 }, "Forward"]]);
for (const role of ["menuitem", "tab", "checkbox", "switch", "option", "link"])
  add(["form", {}, input({ type: "password" }), ["div", { role, "#target": 1 }, "Forward"]]);
add(["a", { href: "/orders/1?b=2&a=1&gclid=9#x", "#target": 1 }, "Open"], ["a", { href: "#", "#target": 1 }, "Here"]);
add(["button", { "#target": 1 }, ["svg", {}, ["path", { d: "M1 2h3" }]]], ["button", { "#target": 1 }, ["svg", {}, ["use", { href: "#bin" }]]]);
add(["form", { action: "/save" }, ["button", { value: "3", name: "n", "data-testid": "t", "#target": 1 }, "Save"]]);
add(["div", { "#shadow": [["p", {}, "In here"], go({ "aria-expanded": "true" })] }, ["h1", {}, "Outside"]]);
for (const url of ["https://cookies.test/cmp?visit=1", "https://a.test/orders/1?page=2"])
  for (const top of [true, false])
    pages.push({ url, top, children: [["div", {}, "Everything for your next trip", go()]] });

function described() {
  return pages.map(({ url = "https://site.test/", top = true, children }) => {
    const marked = [];
    const p = page(children.map((child) => build(child, marked)), { url, parent: top ? undefined : {} });
    return {
      url,
      top,
      page: children,
      targets: marked.map((el, i) => {
        // One at a time under the pointer.
        el.box = [0, 0, 40, 40];
        p.doc.elementFromPoint = () => el;
        if (el.getRootNode().host) p.doc.elementFromPoint = () => el.getRootNode().host;
        const { Ok } = p.hit("Press", 5, 5);
        assert.ok(Ok, JSON.stringify([children, i]));
        const { keys, state, flags, context } = Ok.target;
        // Without styles, nothing tells text from a control in Ladybird.
        return { keys, state, flags: flags & ~128, context };
      }),
    };
  });
}

test("the record of described controls is up to date", () => {
  const now = described();
  if (process.env.UPDATE) fs.writeFileSync(file, JSON.stringify(now).replaceAll('},{"url"', '},\n{"url"') + "\n");
  const before = JSON.parse(fs.readFileSync(file, "utf8"));
  assert.ok(now.length > 200, String(now.length));
  assert.equal(now.length, before.length);
  now.forEach((entry, i) => assert.deepEqual(entry, before[i], JSON.stringify(entry.page)));
});
