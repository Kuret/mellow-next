// Only the isolated world has the binding. Use the creator's rules for
// about:blank and srcdoc, which never pass through the network hook.
(() => {
    let source = window;
    try {
        while (source !== source.parent && /^about:(blank|srcdoc)/.test(source.location.href))
            source = source.parent;
        if (source.location.href.split('#', 1)[0] !== address) return;
    } catch { return; }
    if (source !== window && inherited) {
        const css = new CSSStyleSheet();
        css.replaceSync(inherited);
        document.adoptedStyleSheets = [...document.adoptedStyleSheets, css];
    }
    if (!generic) return;
    const classes = new Set(), ids = new Set();
    const seen = new Set();
    let scheduled = false;
    function flush() {
        scheduled = false;
        while (classes.size || ids.size) {
            const take = set => {
                const batch = Array.from(set).slice(0, 64);
                for (const value of batch) set.delete(value);
                return batch;
            };
            globalThis.mellowSelectors(JSON.stringify([token, take(classes), take(ids)]));
        }
    }
    function add(set, value) {
        if (!value || value.length > 128 || seen.size >= 8192) return;
        const key = (set === ids ? '#' : '.') + value;
        if (seen.has(key)) return;
        seen.add(key);
        set.add(value);
        if (!scheduled) {
            scheduled = true;
            queueMicrotask(flush);
        }
    }
    function inspect(node) {
        if (node.nodeType !== Node.ELEMENT_NODE) return;
        add(ids, node.id);
        for (const name of node.classList) add(classes, name);
    }
    function visit(node) {
        inspect(node);
        for (const child of node.querySelectorAll?.('[id],[class]') ?? []) inspect(child);
    }
    new MutationObserver(changes => {
        for (const change of changes) {
            if (change.type === 'attributes') inspect(change.target);
            else for (const node of change.addedNodes) visit(node);
        }
    }).observe(document, {subtree:true, childList:true, attributeFilter:['id','class']});
    visit(document);
})();
