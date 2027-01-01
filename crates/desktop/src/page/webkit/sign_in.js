// Executed only by a native call in a dedicated main-frame content world.
// The symbol is an own property of this world's global, never a DOM name.
const {session, origin, verifyFrame, forms, submits} = JSON.parse(mellowMeta);
const key = Symbol.for("app.mellownext.signin");
const prior = Object.getOwnPropertyDescriptor(globalThis, key)?.value;
prior?.stop();
const doc = document;
const root = doc.documentElement;
const marker = globalThis[Symbol.for("app.mellownext.document")];
if (!verifyFrame && marker?.document !== doc) return "Unsafe";
if (self !== top || !isSecureContext || self.origin !== origin || location.origin !== origin ||
    !globalThis.navigation?.currentEntry || navigation.transition) return "Unsafe";
const entry = navigation.currentEntry;
const api = prior?.api ?? mellowForms(doc);
const listeners = new AbortController();
const options = {capture:true, signal:listeners.signal};
// At most one report and one offer wait for the native reader. Neither has a value.
const waiting = {report:null, offer:null};
let alive = true, pending, choice;
function live() {
    return alive && document === doc && doc.documentElement === root &&
        self === top && isSecureContext && self.origin === origin && location.origin === origin &&
        Document.prototype.hasFocus.call(doc) && doc.visibilityState === "visible";
}
function current() {
    return live() && navigation.currentEntry === entry && !navigation.transition;
}
function cancel() { choice = null; }
function stop() {
    alive = false;
    listeners.abort();
    cancel();
    api.stop();
    pending?.("Stopped");
    pending = waiting.report = waiting.offer = null;
}
function publish(kind, data) {
    const text = JSON.stringify(data);
    if (pending) {
        pending(text);
        pending = null;
    } else waiting[kind] = text;
}
function read() {
    if (!alive || pending) return "Stopped";
    for (const kind of ["report", "offer"]) {
        const data = waiting[kind];
        if (data) {
            waiting[kind] = null;
            return data;
        }
    }
    return new Promise(resolve => { pending = resolve; });
}
function prepare({ticket, target, deadline}) {
    cancel();
    if (!current() || !api.prepare(target) || Date.now() >= deadline) return "Refused";
    choice = {ticket, target, deadline, until:performance.now() + 60000};
    return "Prepared";
}
function valid(active) {
    return choice === active && Date.now() < active.deadline &&
        performance.now() < active.until && current();
}
function fill(ticket, values) {
    const active = choice;
    if (!active || active.ticket !== ticket) return "Refused";
    const guard = () => valid(active);
    // A site may select a username or code from inside an input listener.
    if (!verifyFrame) marker.privateFields = true;
    try { return api.fill(active.target, values, guard); }
    catch { return "Partial"; }
    finally { cancel(); }
}
// The only ways out for a typed login, and only after the owner confirmed the
// save. Values never contain a line break, so they need no encoding.
function pack(login) {
    return login ? login.username + "\n" + login.password : "Refused";
}
function take(id) { return pack(api.take(id, live)); }
function capture(ticket) {
    const active = choice;
    if (!active || active.ticket !== ticket) return "Refused";
    try { return pack(api.capture(active.target, () => valid(active))); }
    finally { cancel(); }
}
function drop(id) {
    cancel();
    if (id) {
        api.drop(id);
        waiting.offer = null;
    }
}
addEventListener("pagehide", stop, options);
addEventListener("blur", cancel, options);
addEventListener("visibilitychange", cancel, options);
if (forms) {
    navigation.addEventListener("navigate", stop, options);
    navigation.addEventListener("currententrychange", stop, options);
} else {
    // A site often changes its address after a sign-in without replacing the
    // document. That keeps the question. pagehide and the native load signals
    // end it with the document, and so does hiding the page.
    addEventListener("visibilitychange", stop, options);
}
Object.defineProperty(globalThis, key, {
    configurable:true, value:{session, api, read, prepare, fill, take, capture, drop, stop}
});
// Install the revocation hooks before suspending for the Mac frame check.
// A later watch or cancellation must win even if this reply arrives last.
if (verifyFrame) {
    const verified = await webkit.messageHandlers.mellowSignIn.postMessage(session);
    if (!alive || verified !== "OK" || !current()) return "Unsafe";
}
if (submits) api.watchSubmits(({id, source, remaining}) =>
    publish("offer", {offer:{id, source, remaining:Math.floor(remaining)}}), live);
if (!forms) return "Watching";
api.watch(report => publish("report", report));
// Watch publishes synchronously unless this document exhausted its budget.
return waiting.report ? read() : "Stopped";
