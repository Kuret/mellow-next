package app.mellownext.lab

import android.os.Handler
import android.os.Looper
import android.webkit.WebView
import androidx.compose.runtime.*
import app.mellownext.core.webAddress

// Do not include link text, a page title, or an address in saved UI state.
internal class SiteLink(val url: String)

internal class SiteLinks(private val page: MobileTab) {
    var current by mutableStateOf<SiteLink?>(null)
        private set

    private var generation = 0L

    private fun eligible() =
        page.alive &&
            page.visible &&
            page.fullscreen == null &&
            page.focused &&
            page.hasCommit &&
            !page.recovered &&
            page.failure == null &&
            page.questions.current == null &&
            !page.reviewingDevices &&
            page.uploads.current == null &&
            page.downloads?.active == null

    fun reset() {
        current = null
        generation++
    }

    fun dismiss(link: SiteLink) {
        if (link === current) reset()
    }

    fun take(link: SiteLink): String? {
        if (link !== current) return null
        reset()
        return link.url.takeIf { eligible() }
    }

    fun offer(raw: String?): Boolean {
        // A long press has no menu here. It doesn't get in the way of the pair.
        if (page.comparison != null) return false
        if (!eligible() || current != null) return false
        val link = raw?.let { webAddress(it) } ?: return false
        generation++
        current = SiteLink(link.url)
        return true
    }

    // WebView's hit result for a linked image can describe the image itself.
    // Ask for the anchor instead. Ignore delayed callbacks across another
    // touch, navigation, pane change, menu or renderer replacement.
    fun imageAnchor(onResult: (String) -> Unit): ((String?) -> Unit)? {
        if (!eligible() || current != null) return null
        val token = ++generation
        val start = System.nanoTime()
        return { href ->
            if (token == generation) {
                generation++
                if (eligible() && System.nanoTime() - start in 0L..2_000_000_000L)
                    href?.let { webAddress(it) }?.let { onResult(it.url) }
            }
        }
    }

    fun fromWebView(view: WebView, popup: Boolean = false): Boolean {
        val hit = view.hitTestResult
        fun present(url: String): Boolean {
            if (!popup) return offer(url)
            page.openLink(url)
            return true
        }
        return when (hit.type) {
            WebView.HitTestResult.SRC_ANCHOR_TYPE -> hit.extra?.let(::present) ?: false
            WebView.HitTestResult.SRC_IMAGE_ANCHOR_TYPE -> {
                val receive = imageAnchor { present(it) } ?: return false
                val handler =
                    Handler(Looper.getMainLooper()) {
                        receive(it.peekData()?.getString("url"))
                        true
                    }
                view.requestFocusNodeHref(handler.obtainMessage())
                true
            }
            else -> false
        }
    }
}
