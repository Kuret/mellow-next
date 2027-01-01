// Generic cosmetic rules depend on class names and ids that only the page
// knows. Send new names to the app and hide what it answers. The names stay
// on this device. This runs in Mellow's own script world, in every frame.
(location => {
    const channel = webkit.messageHandlers.names;
    // An in-page address change must not look like another document.
    const url = location.href.split("#", 1)[0];
    const seen = new Set();
    let classes = [], ids = [], waiting = false, sheet;

    function add(list, name) {
        if (!name || name.length > 256 || seen.size >= 20000 || seen.has(name)) return;
        seen.add(name);
        list.push(name);
    }
    function note(element) {
        for (const name of element.classList) add(classes, name);
        add(ids, element.id);
    }
    function visit(node) {
        if (node.nodeType !== 1) return;
        note(node);
        for (const element of node.querySelectorAll("[class],[id]")) note(element);
    }
    function hide(css) {
        if (!sheet) sheet = new CSSStyleSheet();
        sheet.replaceSync([...sheet.cssRules].map(rule => rule.cssText).join("\n") + css);
        if (!document.adoptedStyleSheets.includes(sheet))
            document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
    }
    async function send() {
        const message = { url, classes: classes.splice(0, 500), ids: ids.splice(0, 500) };
        let css = null;
        try { css = await channel.postMessage(JSON.stringify(message)); } catch { /* Closed. */ }
        waiting = false;
        // Blocking is off here, or this page has no generic rules.
        if (typeof css !== "string") return observer.disconnect();
        if (css) hide(css);
        schedule(100);
    }
    function schedule(wait) {
        if (waiting || !(classes.length || ids.length)) return;
        waiting = true;
        setTimeout(send, wait);
    }
    const observer = new MutationObserver(changes => {
        for (const change of changes) {
            if (change.type === "attributes") note(change.target);
            else change.addedNodes.forEach(visit);
        }
        schedule(seen.size > 500 ? 100 : 0);
    });
    observer.observe(document, {
        subtree: true, childList: true, attributes: true, attributeFilter: ["class", "id"],
    });
    visit(document.documentElement ?? document);
    schedule(0);
})
