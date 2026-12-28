// An isolated top-frame script waits for commands. Sending a reply to a
// script message leaves the site's real user activation alone, including
// between pointerdown and click. There is no timer or idle traffic.
(() => {
    const channel = webkit.messageHandlers.page;
    let active = 0;
    let sheet;

    async function run(ticket) {
        const hello = await channel.postMessage("open\n" + location.origin);
        if (ticket !== active || typeof hello !== "string") return;
        const split = hello.indexOf("\n");
        const generation = hello.slice(0, split);
        const css = hello.slice(split + 1);
        try {
            if (css || sheet) {
                if (!sheet) {
                    sheet = new CSSStyleSheet();
                    document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
                }
                sheet.replaceSync(css);
            }
        } catch { /* History and fullscreen still work without cosmetic rules. */ }

        while (ticket === active) {
            const uri = location.href;
            const cmd = await channel.postMessage(generation + "\n" + (uri.length <= 8192 ? uri : ""));
            if (typeof cmd !== "string" || ticket !== active) return;
            if (cmd === "exit" && document.fullscreenElement)
                document.exitFullscreen().catch(() => {});
            // An address request just asks for the next current location.
        }
    }

    function connect() {
        run(++active).catch(() => {});
    }
    addEventListener("pagehide", e => { if (e.isTrusted) active++; }, true);
    addEventListener("pageshow", e => { if (e.isTrusted && e.persisted) connect(); }, true);
    connect();
})();
