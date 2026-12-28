// The GTK chooser doesn't identify the frame or distinguish directories.
// Accept only a recent activation of a top-level file input. This script
// runs in Mellow's isolated world, before the document's own listeners.
(() => {
    let candidate, review, activated = -Infinity;
    function arm(event) {
        if (!event.isTrusted) return;
        activated = performance.now();
        candidate = null;
    }
    addEventListener("pointerdown", arm, true);
    addEventListener("keydown", arm, true);
    addEventListener("click", event => {
        arm(event);
        const file = event.composedPath()[0];
        if (file instanceof HTMLInputElement && file.type === "file" &&
            !file.webkitdirectory && !file.hasAttribute("webkitdirectory") &&
            performance.now() - activated < 3000) {
            candidate = { file, event, activated };
            activated = -Infinity;
        }
    }, true);
    function valid(file, multiple) {
        return file?.isConnected && file.ownerDocument === document &&
            file.type === "file" && !file.disabled && file.multiple === multiple &&
            !file.webkitdirectory && !file.hasAttribute("webkitdirectory") &&
            !(document.activeElement instanceof HTMLIFrameElement) &&
            !(document.activeElement instanceof HTMLFrameElement);
    }
    globalThis.mellowChoose = (id, multiple, answer) => {
        if (answer) {
            const item = review;
            review = null;
            return item?.id === id && valid(item.file, multiple);
        }
        const item = candidate;
        candidate = review = null;
        if (!item || item.event.defaultPrevented ||
            performance.now() - item.activated >= 3000 || !valid(item.file, multiple)) {
            return false;
        }
        review = { id, file: item.file };
        return true;
    };
    addEventListener("pagehide", () => { candidate = review = null; });
})();
