((css, rules) => {
    const install = () => {
        if (!document.documentElement) return;
        const style = document.createElement('style');
        style.textContent = css;
        document.documentElement.append(style);
        observer.disconnect();
    };
    const observer = new MutationObserver(install);
    observer.observe(document, { childList: true });
    install();
})
