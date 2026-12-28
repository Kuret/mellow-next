package app.mellownext.lab

import android.view.View
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

// Capability for one loaded document in one native view. A reload at an
// identical URL still gets a different ticket. Neither the capability nor the
// provider's response belongs in preferences, WebExtension messages or sync.
internal class PageTicket(val origin: String, val url: String)

internal class PageAccess(
    private val page: MobileTab,
    private val ownsPane: (MobileTab) -> Boolean,
) {
    var screen: View? = null
        private set

    private var showingAddress: (String) -> Boolean = { false }
    private var ticket by mutableStateOf<PageTicket?>(null)

    private fun ordinary() =
        page.sites != null &&
            page.comparison == null &&
            page.partition == null &&
            page.privateContext == null &&
            !page.recovered &&
            !page.localResult

    val current: PageTicket?
        get() = ticket?.takeIf {
            page.alive &&
                page.visible &&
                ordinary() &&
                ownsPane(page) &&
                page.activeOrigin == it.origin &&
                page.url == it.url &&
                showingAddress(it.url)
        }

    fun attach(view: View, showing: (String) -> Boolean) {
        invalidate()
        screen = view
        showingAddress = showing
        ready()
    }

    fun detach(view: View) {
        if (screen !== view) return
        invalidate()
        screen = null
        showingAddress = { false }
    }

    fun ready() {
        if (screen == null || !ordinary()) return
        val origin = page.activeOrigin ?: return
        if (!origin.startsWith("https://") || !showingAddress(page.url)) return
        if (ticket == null) ticket = PageTicket(origin, page.url)
    }

    fun invalidate() {
        ticket = null
        page.media?.cancel(page)
        page.forms.revoke()
    }
}
