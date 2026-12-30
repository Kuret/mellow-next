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

    private var latest: Entry? = null
    private var displayed: Entry? = null

    fun completed(url: String, sameDocument: Boolean, provenGet: Boolean, error: Boolean = false) {
        if (error || webAddress(url) == null) {
            latest = null
            return
        }
        val parent = latest?.document
        val document =
            when {
                !sameDocument -> Document(url, provenGet)
                parent != null && sameWebOrigin(parent.root, url) -> parent
                else -> Document(url, false)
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
                if (prior != null && sameWebOrigin(prior.url, url)) {
                    if (prior.url == url) return null
                    val share = prior.document.share && requests.canShare(url)
                    displayed = Entry(url, Document(prior.document.root, share))
                    return Commit(share, true)
                }
                Entry(url, Document(url, requests.canShare(url)))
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
