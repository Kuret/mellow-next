package app.mellownext.lab

import android.view.View
import android.view.autofill.AutofillManager
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import org.mozilla.geckoview.GeckoView

// Capability for one loaded document in one native view. A reload at an
// identical URL still gets a different ticket. Neither the capability nor the
// provider's response belongs in preferences, WebExtension messages or sync.
internal class FormTicket(val origin: String, val url: String)

internal class PageAutofill(
    private val page: MobileTab,
    private val ownsPane: (MobileTab) -> Boolean,
) {
    private var screen: View? = null
    private var showingAddress: (String) -> Boolean = { false }
    private var ticket by mutableStateOf<FormTicket?>(null)
    private var request: FormTicket? = null
    private var serving = false
    var approved by mutableStateOf(false)
        private set

    private fun ordinary() =
        page.sites != null &&
            page.partition == null &&
            page.privateContext == null &&
            !page.recovered &&
            !page.localResult

    val offer: FormTicket?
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
        if (ticket == null) ticket = FormTicket(origin, page.url)
    }

    fun invalidate() {
        ticket = null
        revoke()
    }

    fun approve(reviewed: FormTicket): Boolean {
        if (offer !== reviewed) return false
        approved = true
        update()
        return true
    }

    fun revoke() {
        approved = false
        update()
    }

    // The shield temporarily takes input focus while the selected pane is
    // still visible. Changing pane or leaving the browser ends consent.
    fun update() {
        if (approved && offer == null) approved = false
        val enable = approved && page.focused
        if (serving == enable) return
        serving = enable
        request = null
        val view = screen ?: return
        view.importantForAutofill =
            if (enable) View.IMPORTANT_FOR_AUTOFILL_YES
            else View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
        if (view is GeckoView) view.setAutofillEnabled(enable)
        // The Autofill context belongs to the activity. Cancel only if this
        // view had actually enabled it. Never commit a departed page as a save.
        if (!enable) {
            runCatching { view.context.getSystemService(AutofillManager::class.java)?.cancel() }
        }
    }

    fun available(view: View? = screen): Boolean =
        serving &&
            approved &&
            screen === view &&
            view != null &&
            page.focused &&
            view.isAttachedToWindow &&
            view.isShown &&
            view.hasWindowFocus() &&
            offer != null

    fun provide(view: View): Boolean {
        if (!available(view)) return false
        request = ticket
        return true
    }

    fun accept(view: View): Boolean {
        if (request == null || request !== ticket || !available(view)) return false
        // A provider can edit the page without sending any keyboard events.
        // Mark a draft without reading, serializing or logging its contents.
        page.userInput()
        return true
    }
}
