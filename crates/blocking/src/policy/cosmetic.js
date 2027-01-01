// Runs in the adapter's isolated world. The inputs are a verified stylesheet
// and adblock's JSON records. Never interpret a rule as JavaScript.
((css, encoded) => {
    const rules = encoded.map(rule => JSON.parse(rule));
    function matches(pattern, value) {
        const re = /^\/(.*)\/([imu]*)$/.exec(pattern);
        if (!re) return value.includes(pattern);
        // Keep list expressions small and reject quantified groups.
        if (re[1].length > 256 || /\)[*+?{]/.test(re[1])) return false;
        return new RegExp(re[1], re[2]).test(value.slice(0, 4096));
    }
    function select(node, type, arg) {
        switch (type) {
            case "css-selector":
                return node.querySelectorAll(arg);
            case "has-text":
                return matches(arg, node.textContent) ? [node] : [];
            case "min-text-length":
                return node.textContent.length >= Number(arg) ? [node] : [];
            case "matches-path":
                return matches(arg, location.pathname + location.search) ? [node] : [];
            case "matches-attr": {
                const [name, value] = arg.split("=");
                return Array.from(node.attributes).some(a => matches(name, a.name) &&
                    (value === undefined || matches(value, a.value))) ? [node] : [];
            }
            case "matches-css":
            case "matches-css-before":
            case "matches-css-after": {
                const colon = arg.indexOf(":");
                if (colon < 1) return [];
                const pseudo = type === "matches-css" ? null : "::" + type.slice(12);
                const style = getComputedStyle(node, pseudo);
                const value = style.getPropertyValue(arg.slice(0, colon).trim());
                return matches(arg.slice(colon + 1).trim(), value) ? [node] : [];
            }
            case "upward": {
                if (/^\d+$/.test(arg)) {
                    const count = Number(arg);
                    if (count > 255) return [];
                    for (let i = 0; node && i < count; ++i) node = node.parentElement;
                } else {
                    node = node.parentElement?.closest(arg);
                }
                return node ? [node] : [];
            }
            case "xpath": {
                const result = document.evaluate(arg, node, null, XPathResult.ORDERED_NODE_SNAPSHOT_TYPE, null);
                const out = [];
                for (let i = 0; i < Math.min(result.snapshotLength, 4096); ++i) {
                    const item = result.snapshotItem(i);
                    if (item.nodeType === 1) out.push(item);
                }
                return out;
            }
            default: return [];
        }
    }
    function apply(node, action) {
        switch (action?.type) {
            case "remove": node.remove(); break;
            case "remove-attr": node.removeAttribute(action.arg); break;
            case "remove-class": node.classList.remove(action.arg); break;
            case "style": {
                const style = document.createElement("span").style;
                style.cssText = action.arg;
                for (const prop of style) {
                    node.style.setProperty(prop, style.getPropertyValue(prop), style.getPropertyPriority(prop));
                }
                break;
            }
            case undefined: node.style.setProperty("display", "none", "important");
        }
    }
    let scheduled = false;
    let sheet;
    const observer = new MutationObserver(() => {
        if (scheduled) return;
        scheduled = true;
        requestAnimationFrame(run);
    });
    function run() {
        scheduled = false;
        if (!document.documentElement) return;
        observer.disconnect();
        if (css && !sheet?.isConnected) {
            sheet = document.createElement("style");
            sheet.textContent = css;
            document.documentElement.append(sheet);
        }
        if (!rules.length) return;
        for (const rule of rules) {
            try {
                let nodes = [document];
                for (const {type, arg} of rule.selector) {
                    const next = new Set();
                    for (const node of nodes) {
                        for (const match of select(node, type, arg)) {
                            next.add(match);
                            if (next.size === 4096) break;
                        }
                        if (next.size === 4096) break;
                    }
                    nodes = next;
                    if (!next.size) break;
                }
                for (const node of nodes) if (node !== document) apply(node, rule.action);
            } catch {
                // Invalid selectors and unsupported actions affect just this rule.
            }
        }
        observer.observe(document, { childList: true, subtree: true, attributes: true, characterData: true });
    }
    if (document.documentElement) run();
    else {
        const ready = new MutationObserver(() => {
            if (!document.documentElement) return;
            ready.disconnect();
            run();
        });
        ready.observe(document, { childList: true });
    }
})
