// A frame without an address of its own shows what its parent wrote into it.
// Use the rules of the document it belongs to. Rules check `location`, so
// give them that one. A parent of another site is out of reach, as it should be.
(() => {
    let owner = window;
    try {
        while (owner !== owner.parent && /^about:(blank|srcdoc)/.test(owner.location.href))
            owner = owner.parent;
        owner.location.href;
    } catch { owner = window; }
    return owner.location;
})()
