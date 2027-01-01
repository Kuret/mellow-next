// Executed only by a native call in a dedicated main-frame content world.
// The symbol is an own property of this world's global, never a DOM name.
const {session, origin, verifyFrame} = JSON.parse(mellowMeta);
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
let alive = true, pending, last, choice;
function current() {
    return alive && document === doc && doc.documentElement === root &&
        self === top && isSecureContext && self.origin === origin && location.origin === origin &&
        navigation.currentEntry === entry && !navigation.transition &&
        Document.prototype.hasFocus.call(doc) && doc.visibilityState === "visible";
}
function cancel() { choice = null; }
function stop() {
    alive = false;
    listeners.abort();
    cancel();
    api.stop();
    pending?.("Stopped");
    pending = last = null;
}
function read() {
    if (!alive || pending) return "Stopped";
    if (last) {
        const report = last;
        last = null;
        return report;
    }
    return new Promise(resolve => { pending = resolve; });
}
function prepare({ticket, target, deadline}) {
    cancel();
    if (!current() || !api.prepare(target) || Date.now() >= deadline) return "Refused";
    choice = {ticket, target, deadline, until:performance.now() + 60000};
    return "Prepared";
}
function fill(ticket, values) {
    const active = choice;
    if (!active || active.ticket !== ticket) return "Refused";
    const guard = () => choice === active && Date.now() < active.deadline &&
        performance.now() < active.until && current();
    // A site may select a username or code from inside an input listener.
    if (!verifyFrame) marker.privateFields = true;
    try { return api.fill(active.target, values, guard); }
    catch { return "Partial"; }
    finally { cancel(); }
}
addEventListener("pagehide", stop, options);
addEventListener("blur", cancel, options);
addEventListener("visibilitychange", cancel, options);
navigation.addEventListener("navigate", stop, options);
navigation.addEventListener("currententrychange", stop, options);
Object.defineProperty(globalThis, key, {
    configurable:true, value:{session, api, read, prepare, fill, stop, cancel}
});
// Install the revocation hooks before suspending for the Mac frame check.
// A later watch or cancellation must win even if this reply arrives last.
if (verifyFrame) {
    const verified = await webkit.messageHandlers.mellowSignIn.postMessage(session);
    if (!alive || verified !== "OK" || !current()) return "Unsafe";
}
api.watch(report => {
    const data = JSON.stringify(report);
    if (pending) {
        pending(data);
        pending = null;
    } else last = data;
});
// Watch publishes synchronously unless this document exhausted its budget.
return last ? read() : "Stopped";
