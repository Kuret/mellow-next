package app.mellownext.lab

import app.mellownext.core.sameWebOrigin
import app.mellownext.core.webAddress

/**
 * Chromium reports navigation completion before posting WebViewClient callbacks. An inline rewrite
 * can leave view.url ahead of both onPageStarted and doUpdateVisitedHistory. Keep the method proof
 * with the original document until the URL is actually visible.
 */
internal class ChromiumLocation(
    private val requests: NavigationPolicy,
    private val nativeEvents: Boolean,
) {
    private class Document(val root: String, val share: Boolean)

    private class Entry(val url: String, val document: Document)

    data class Commit(val share: Boolean, val sameDocument: Boolean)

    // AndroidX reuses the Page key when Chromium restores a cached document.
    // Once evicted, a new GET at a former receipt address does not by itself
    // distinguish a history traversal from the original form result.
    private val pages = linkedMapOf<Any, Document>()
    private val localVisits = mutableSetOf<Int>()

    private var latest: Entry? = null
    private var displayed: Entry? = null

    // A collision can only withhold a visit. Keep no private URL list.
    private fun ambiguous(key: Int) = localVisits.size >= 128 || key in localVisits

    private fun rememberLocal(key: Int) {
        if (localVisits.size < 128) localVisits.add(key)
    }

    fun deleted(page: Any) {
        val removed = pages.remove(page) ?: return
        if (latest?.document === removed) latest = null
        if (displayed?.document === removed) displayed = null
    }

    fun completed(
        url: String,
        sameDocument: Boolean,
        provenGet: Boolean,
        error: Boolean = false,
        page: Any? = null,
        traversal: Boolean = false,
    ) {
        val canonical = webAddress(url)?.url
        if (error || canonical == null) {
            if (page != null) deleted(page)
            latest = null
            return
        }
        val parent = latest?.document
        val cached = page?.let { pages[it] }
        // Ignore an in-page callback from a different, now-cached page.
        if (sameDocument && cached != null && cached !== parent) return
        val key = canonical.substringBefore('#').hashCode()
        val document =
            when {
                sameDocument -> {
                    val source = if (page == null) parent else cached
                    if (source != null && sameWebOrigin(source.root, url)) source
                    else Document(url, false)
                }
                traversal && cached != null ->
                    if (sameWebOrigin(cached.root, url)) cached else Document(url, false)
                else -> Document(url, provenGet && (!traversal || !ambiguous(key)))
            }
        if (!document.share) rememberLocal(key)
        if (page != null) {
            pages[page] = document
            if (pages.size > 128) pages.remove(pages.keys.first())
        }
        latest = Entry(url, document)
    }

    fun started() {
        displayed = null
    }

    fun visible(url: String): Commit? {
        val prior = displayed
        val incoming =
            if (nativeEvents) {
                latest?.takeIf { it.url == url } ?: return null
            } else {
                // Legacy providers give no document identity. An address change
                // without a page start can retain a form, but not grant GET proof.
                val key = webAddress(url)?.url?.substringBefore('#')?.hashCode() ?: return null
                if (prior != null && sameWebOrigin(prior.url, url)) {
                    if (prior.url == url) return null
                    val share = prior.document.share && requests.canShare(url)
                    if (!share) rememberLocal(key)
                    displayed = Entry(url, Document(prior.document.root, share))
                    return Commit(share, true)
                }
                val share = requests.legacyCommit(url, ambiguous(key))
                if (!share) rememberLocal(key)
                Entry(url, Document(url, share))
            }
        if (prior?.url == url && prior.document === incoming.document) return null
        displayed = incoming
        return Commit(incoming.document.share, prior?.document === incoming.document)
    }

    fun belongs(url: String, visible: String): Boolean {
        val active = displayed ?: return false
        return active.url == visible && (url == visible || url == active.document.root)
    }
}
