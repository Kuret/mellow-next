package app.mellownext.lab

import app.mellownext.core.webAddress

/**
 * WebView reports HTTP methods on a different callback from the navigation identity. Only attach a
 * method to a matching initial request. A server redirect cannot make a submission shareable, even
 * if a separate GET starts in the meantime.
 */
internal class NavigationPolicy {
    private class Load(
        val key: Any,
        val first: String,
        var get: Boolean,
        var blocked: Boolean,
    ) {
        var target = first
        var redirected = false
    }

    private var current: Load? = null
    private var typed: String? = null
    private var direct: String? = null

    private fun address(url: String) = webAddress(url)?.url?.substringBefore('#')

    /** loadUrl issues a GET. Consume this hint at most once and never for a page action. */
    @Synchronized
    fun open(url: String) {
        typed = address(url)
        direct = typed
    }

    @Synchronized
    fun start(key: Any, url: String, fromPage: Boolean) {
        val first = address(url)
        val requested = typed
        typed = null
        direct = null
        // The method callback has no ID. Concurrent loads of the same URL
        // cannot be distinguished. Let the next separate visit establish proof.
        val ambiguous = current?.first == first
        current = first?.let { Load(key, it, !fromPage && it == requested, ambiguous) }
    }

    @Synchronized
    fun request(url: String, get: Boolean, redirect: Boolean = false) {
        val source = address(url)
        direct = if (get && !redirect) source else null
        if (typed != direct) typed = null
        val load = current ?: return
        if (redirect || source != load.first) return
        if (!get) load.blocked = true else if (!load.redirected) load.get = true
    }

    @Synchronized
    fun redirect(key: Any, url: String) {
        val load = current?.takeIf { it.key === key } ?: return
        val target = address(url)
        if (!load.get || target == null) load.blocked = true
        load.redirected = true
        if (target != null) load.target = target
    }

    /** Consume the evidence for every completion, including errors and downloads. */
    @Synchronized
    fun finish(key: Any, url: String): Boolean {
        val load = current?.takeIf { it.key === key } ?: return false
        current = null
        return load.get && !load.blocked && address(url) == load.target
    }

    // On older providers a callback for Back can look just like a fresh GET.
    // Once a local result has used this address, require an explicit loadUrl.
    @Synchronized
    fun legacyCommit(url: String, ambiguous: Boolean): Boolean {
        val requested = typed
        typed = null
        return canShare(url) && (!ambiguous || requested == direct)
    }

    // Providers without NavigationListener can prove only a direct request.
    @Synchronized fun canShare(url: String): Boolean = direct?.let { it == address(url) } == true
}
