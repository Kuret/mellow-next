package app.mellownext.lab

import app.mellownext.core.webAddress

/**
 * Record the method only for the current main document. A redirect chain that began as a form
 * submission cannot become a shareable navigation mid-flight.
 */
internal class NavigationPolicy {
    private var allowed: String? = null
    private var sensitive = false

    @Synchronized
    fun request(url: String, get: Boolean, redirect: Boolean = false) {
        sensitive = !get || (redirect && sensitive)
        allowed = if (!sensitive) webAddress(url)?.url else null
    }

    @Synchronized
    fun canShare(url: String): Boolean {
        val page = webAddress(url) ?: return false
        return !sensitive && allowed?.substringBefore('#') == page.url.substringBefore('#')
    }
}
