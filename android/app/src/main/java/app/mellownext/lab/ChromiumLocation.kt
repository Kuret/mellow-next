package app.mellownext.lab

import app.mellownext.core.sameWebOrigin
import app.mellownext.core.webAddress

// The displayed Page and each one the history cache holds can keep an icon,
// none larger than a tab accepts.
private const val PAGE_ICONS = HISTORY_PAGES + 1
private const val ICON_BYTES = 64 * 64 * 4

/**
 * Chromium reports navigation completion before posting WebViewClient callbacks. An inline rewrite
 * can leave view.url ahead of both onPageStarted and doUpdateVisitedHistory. Keep the method proof
 * with the original document until the URL is actually visible.
 */
internal class ChromiumLocation(
    private val requests: NavigationPolicy,
    private val nativeEvents: Boolean,
) {
    private class Document(val root: String, val share: Boolean) {
        var edited = false
        var icon: SitePixels? = null
    }

    private class Entry(val url: String, val document: Document)

    data class Commit(
        val share: Boolean,
        val sameDocument: Boolean,
        val restored: Boolean = false,
        val edited: Boolean = false,
        val icon: SitePixels? = null,
    )

    // AndroidX reuses the Page key when Chromium restores a cached document.
    // Once evicted, a new GET at a former receipt address does not by itself
    // distinguish a history traversal from the original form result.
    private val pages = linkedMapOf<Any, Document>()
    private val localVisits = mutableSetOf<Int>()

    private var latest: Entry? = null
    private var displayed: Entry? = null
    private var restoring: Document? = null

    // WebView sends no icon for a cache hit, and names no source for the ones
    // it does send. A cached Page keeps the icon it received while displayed.
    private val icons = ArrayDeque<Document>()

    // After a restore, an icon still in flight belongs to the page just left.
    private var returned: Document? = null

    private fun forget(document: Document) {
        if (document.icon == null) return
        document.icon = null
        icons.remove(document)
    }

    val takesIcon: Boolean
        get() = returned == null || displayed?.document !== returned

    fun rememberIcon(raster: SitePixels) {
        val document = displayed?.document ?: return
        if (
            document === returned ||
                document.icon != null ||
                raster.bgra.size > ICON_BYTES ||
                !pages.containsValue(document)
        )
            return
        document.icon = raster
        icons.addLast(document)
        if (icons.size > PAGE_ICONS) icons.removeFirst().icon = null
    }

    // A collision can only withhold a visit. Keep no private URL list.
    private fun ambiguous(key: Int) = localVisits.size >= 128 || key in localVisits

    private fun rememberLocal(key: Int) {
        if (localVisits.size < 128) localVisits.add(key)
    }

    fun deleted(page: Any) {
        val removed = pages.remove(page) ?: return
        if (latest?.document === removed) latest = null
        if (restoring === removed) restoring = null
        if (displayed?.document === removed) displayed = null
        if (returned === removed) returned = null
        forget(removed)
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
            restoring = null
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
            val replaced = pages.put(page, document)
            if (replaced != null && replaced !== document) forget(replaced)
            if (pages.size > 128) pages.remove(pages.keys.first())?.let { forget(it) }
        }
        // A script may rewrite the restored address before WebView posts its first visible URL.
        if (!sameDocument) restoring = document.takeIf { traversal && it === cached }
        else if (document !== restoring) restoring = null
        latest = Entry(url, document)
    }

    fun started(edited: Boolean = false) {
        if (edited) displayed?.document?.edited = true
        displayed = null
    }

    fun visible(url: String, edited: Boolean = false, failed: Boolean = false): Commit? {
        if (failed && restoring == null) return null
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
        if (edited) prior?.document?.edited = true
        displayed = incoming
        val restored = restoring === incoming.document
        restoring = null
        if (restored) returned = incoming.document
        else if (returned !== incoming.document) returned = null
        return Commit(
            incoming.document.share,
            prior?.document === incoming.document,
            restored,
            restored && incoming.document.edited,
            incoming.document.icon.takeIf { restored },
        )
    }

    fun belongs(url: String, visible: String): Boolean {
        val active = displayed ?: return false
        return active.url == visible && (url == visible || url == active.document.root)
    }
}
