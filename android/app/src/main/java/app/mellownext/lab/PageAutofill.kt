package app.mellownext.lab

import android.view.View
import android.view.autofill.AutofillManager
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import org.mozilla.geckoview.GeckoView

internal class PageAutofill(private val page: MobileTab) {
    private val screen
        get() = page.access.screen

    val offer
        get() = page.access.current

    private var request: PageTicket? = null
    private var serving = false
    var approved by mutableStateOf(false)
        private set

    fun approve(reviewed: PageTicket): Boolean {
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
        request = offer ?: return false
        return true
    }

    fun accept(view: View): Boolean {
        if (request == null || request !== offer || !available(view)) return false
        // A provider can edit the page without sending any keyboard events.
        // Mark a draft without reading, serializing or logging its contents.
        page.userInput()
        return true
    }
}
