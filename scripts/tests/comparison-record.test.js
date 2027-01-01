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
    (r) => [r, ["div", { id: "onetrust-banner-sdk" }, "We use cookies", go({ id: "onetrust-accept-btn-handler" }, "Accept all")]],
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
// Cookie choices, and what only looks like one.
for (const text of ["Accept", "Alleen noodzakelijke cookies", "OK", "Ok then", "Place your order", "Accept and create account", "Accept and pay", "同意する", "Save my choices"])
  for (const around of [
    { role: "dialog", "aria-label": "Cookie settings" }, { role: "dialog", "aria-label": "Privacy" }, { role: "dialog", "aria-label": "Chocolate chip cookies" },
    { class: "has-consent privacy" }, { id: "ccc" }, { class: "cc-window" },
  ]) add(["div", around, ["p", {}, "You agree to our privacy notice and cookies."], ["span", { class: "toggle on" }], ["i", { role: "switch", "aria-checked": "true" }], go({}, text)]);
// Every platform with each of its buttons, and the button on its own.
const made = (selector, ...children) => {
  const attrs = {};
  for (const [, name, value] of selector.matchAll(/\[([\w-]+)(?:\^?=([^\]]*))?\]/g)) attrs[name] = (value ?? "") + "1";
  const plain = selector.replace(/\[[^\]]*\]/g, "");
  const id = plain.match(/#([\w-]+)/)?.[1], name = plain.match(/\.([\w-]+)/)?.[1];
  if (id) attrs.id = id;
  if (name) attrs.class = "x " + name;
  return [plain.match(/^[\w-]+/)?.[0] ?? "div", attrs, ...children];
};
const { consent_platforms: lines } = JSON.parse(fs.readFileSync(path.resolve(__dirname, "../../crates/compare/src/words.json"), "utf8"));
for (const line of lines) {
  const [boxes, buttons] = line.split(" => ").map((side) => side.split(","));
  for (const box of boxes)
    for (const button of buttons) add(made(box, "We use cookies", made(button, go({}, "Accept all"))), made(button, go({}, "Reject all")));
}
add(["div", { role: "dialog" }, ["h2", {}, "We use cookies"], go({}, "Accept")], ["div", { role: "dialog", "aria-label": "Cookie settings" }, ["main", {}, "Page", go({}, "Accept")]]);
add(["ytd-consent-bump-v2-lightbox", {}, ["div", { class: "eom-buttons" }, go({ "aria-label": "Accept" }, "Accept and pay")]], ["ytd-consent-bump-v2-lightbox", {}, ["div", { class: "eom-buttons" }, go({}, "Reject all")]]);
add(["div", { id: "usercentrics-root", "#shadow": [["p", {}, "We value your privacy"], ["input", { type: "checkbox", "#on": 1 }], go({ "data-testid": "uc-save-button" }, "Save settings")] }]);

// Dialogs that only mention cookies, and prices.
const head = (text, hidden) => ["h2", hidden ? { "#box": [0, 0, 0, 0] } : {}, text];
for (const [attrs, text, ...heads] of [
  [{ "aria-label": "Updates to our Terms of Service and Cookie Policy" }, "I agree"], [{ "aria-label": "Algemene voorwaarden en cookiebeleid" }, "Akkoord"],
  [{ "aria-label": "Términos, privacidad y política de cookies" }, "Acepto"], [{ "aria-label": "Terms of Use and Cookie Policy" }, "Agree and continue"],
  [{ "aria-label": "Payment and cookie settings" }, "Accept"], [{ "aria-label": "Terms and cookie settings" }, "Accept"], [{ "aria-label": "Cookie policy" }, "OK"],
  [{ "aria-label": "Cookie settings" }, "Yes, confirm", head("Delete account?")], [{ "aria-label": "Delete account" }, "Accept", head("We use cookies")],
  [{}, "Yes, confirm", head("Cookie settings", true), head("Delete account?")], [{}, "Accept", head("Cookie settings", true)],
  [{}, "Accept", head("Delete account?", true), head("We use cookies")], [{ "aria-labelledby": "t" }, "Accept", ["h2", { id: "t" }, "We use cookies"]],
])
  add(["div", { role: "dialog", ...attrs }, ...heads, go({}, text)]);
for (const inner of [{ role: "dialog", "aria-label": "Delete account?" }, { role: "dialog" }, { role: "alertdialog", "aria-label": "Are you sure?" }])
  add(["div", { role: "dialog", "aria-label": "Cookie settings" }, ["div", inner, go({}, "Yes, confirm")]]);
add(["div", { id: "didomi-host" }, ["div", { role: "dialog", "aria-label": "Privacy" }, go({ class: "didomi-components-button" }, "Accept")]]);
for (const text of ["Ablehnen für 3,99 €", "Accept €12", "Accept $5", "Accept 5₺", "Reject all 100%", "Accept ＄5", "Accept 12 EUR"]) {
  add(["div", { role: "dialog", "aria-label": "Cookie settings" }, go({}, text)], ["div", { role: "dialog", "aria-label": "Cookie settings" }, go({ "aria-label": "Accept" }, text)]);
  pages.push({ url: "https://cdn.privacy-mgmt.com/index.html?consentUUID=1", top: false, children: [go({}, text)] });
}

// Everything on the page that is selected.
const row = (name, attrs, ...more) => ["tr", attrs, ["td", {}, name], ...more];
for (const pick of [
  [row("Beta", { "aria-selected": "true" }), row("Gamma", { "aria-selected": "false" })],
  [row("Beta", {}, input({ type: "checkbox", "#on": 1 })), row("Gamma", {}, input({ type: "checkbox" }))],
  [row("Beta", {}, input({ type: "checkbox", "#on": 1, "#box": [0, 0, 0, 0] }))],
  [["div", { role: "radio", "aria-checked": "mixed", "aria-label": "Two" }], ["div", { role: "option", "aria-selected": "true" }, "Three"]],
  [["div", { class: "x carousel" }, ["i", { role: "tab", "aria-selected": "true" }, "Two"]], ["i", { role: "tab", "aria-selected": "true" }], ["i", { role: "tab", "aria-selected": "true" }, "Open"]],
])
  for (const attrs of [{}, { role: "combobox", "aria-controls": "x" }])
    add(["table", {}, ...pick], ["p", {}, "Text. ".repeat(400)], ["div", {}, go(attrs, "Delete")]);

// All of a small card or a dialog, and no more than that.
for (const long of ["Undo is not possible after this.", "Words. ".repeat(300)])
  for (const box of [{}, { role: "dialog", "aria-label": "Sure?" }])
    add(["p", {}, "Text. ".repeat(400)], ["div", box, ["div", {}, ["b", {}, "Beta"]], ["div", {}, ["p", {}, long], go({}, "Delete project")]]);
add(["ul", {}, ["li", {}, "One", ["a", { href: "/1", "#target": 1 }, "Open"]], ["li", {}, "Two", ["a", { href: "/2" }, "Open"]]]);
add(["div", {}, ["div", { role: "listbox", tabindex: "0", "aria-label": "Projects", "#target": 1 }, ["div", { role: "option", "aria-selected": "true" }, "Beta"], ["div", { role: "option" }, "Alpha"]]]);
add(["div", {}, go({ "aria-label": "Remove" }, "Beta x")], ["div", {}, ["button", { "aria-pressed": "true" }, "Bold"], go({}, "Apply")]);

// Words on links and pictures, above a button and on its dialog.
for (const attrs of [{ href: "/orders/1/pay", "data-method": "post" }, { href: "/pay?order=5" }, { href: "/news/pay-rise" }, { href: "/next" }, { href: "#", "data-turbo-method": "delete" }])
  for (const text of ["Pay now", "Continue", "Read this long headline about something else. ".repeat(4)])
    add(["form", {}, input({ type: "password" }), ["a", { ...attrs, "#target": 1 }, text]]);
for (const head of ["Confirm your payment", "Confirm and pay", "Log in", "Settings"])
  add(["main", {}, ["h2", {}, head], go({}, "Yes")], ["div", { role: "dialog", "aria-label": head }, go({}, "No")]);
for (const attrs of [{ alt: "Pay now" }, { alt: "Search" }, { title: "Buy" }])
  add(["div", {}, input({ type: "image", "#target": 1, ...attrs })]);
add(["div", {}, go({}, "Word ".repeat(40))], ["div", {}, go({}, "Continue with Google")], ["div", {}, go({}, "Subscribe")]);
for (const name of ["Recovery phrase", "Security answer", "Memorable word", "Passport number", "Clave", "Mother's maiden name", "Search for shoes", "Your message to Bob", "Phone number", "Number shown", "mat-input-3", "user_name"])
  add(["div", {}, input({ "aria-label": name, "#target": 1 })], ["div", {}, input({ id: name, "#target": 1 })]);

for (const url of ["https://cookies.test/cmp?visit=1", "https://consent.youtube.com/m?a=1", "https://sp.a.test/index.html?consentUUID=1", "https://consent.google.evil.test/", "https://consent.google.nl/m", "https://a.test/orders/1?page=2"])
  for (const top of [true, false])
    pages.push({ url, top, children: [["div", { class: "message-container" }, "Everything for your next trip", go({ class: "message-button" }, "Accept")]] });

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
