package app.mellownext.lab

import android.view.View
import android.view.autofill.AutofillManager
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import app.mellownext.core.MobilePasswords
import app.mellownext.core.PasswordPolicy
import app.mellownext.core.PasswordReason
import app.mellownext.core.PasswordState
import org.mozilla.geckoview.GeckoView

internal data class AutofillScope(
    val space: String,
    val revision: ULong,
    val policy: PasswordPolicy,
) {
    val eligible
        get() =
            policy.state == PasswordState.ELIGIBLE &&
                (policy.reason == PasswordReason.UNCONFIGURED || policy.reason == PasswordReason.ALL)
}

// A sync change can land between the two UniFFI calls. Never pair an old
// permission with a newer revision.
internal fun MobilePasswords.autofillScope(space: String): AutofillScope? {
    val before = revision(space)
    val policy = policy(space)
    return if (revision(space) == before) AutofillScope(space, before, policy) else null
}

// Media permissions use the same document but do not depend on password policy.
internal class FormOffer(val document: PageTicket, val scope: AutofillScope) {
    val origin get() = document.origin
}

internal class PageAutofill(private val page: MobileTab) {
    private val screen
        get() = page.access.screen

    var scope: () -> AutofillScope? = { null }
    private var review: FormOffer? = null
    private var approval by mutableStateOf<FormOffer?>(null)
    private var request: FormOffer? = null
    private var serving = false

    val approved get() = approval != null

    val offer: FormOffer?
        get() {
            val document = page.access.current ?: return null
            val current = scope()?.takeIf { it.eligible } ?: return null
            val previous = review
            if (previous?.document === document && previous.scope == current) return previous
            return FormOffer(document, current).also { review = it }
        }

    fun approve(reviewed: FormOffer): Boolean {
        if (offer !== reviewed) return false
        approval = reviewed
        update()
        return approved
    }

    fun revoke() {
        review = null
        approval = null
        update()
    }

    // The shield temporarily takes input focus while the selected pane is
    // still visible. Changing pane or leaving the browser ends consent.
    fun update() {
        if (approved && approval !== offer) approval = null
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

    fun available(view: View? = screen): Boolean {
        if (!serving || screen !== view || view == null) return false
        // A callback can beat the next browser observation after a policy change.
        update()
        return serving && view.isAttachedToWindow && view.isShown && view.hasWindowFocus()
    }

    fun provide(view: View): Boolean {
        if (!available(view)) return false
        request = approval ?: return false
        return true
    }

    fun accept(view: View): Boolean {
        if (!available(view) || request == null || request !== approval) return false
        request = null
        // A provider can edit the page without sending any keyboard events.
        // Mark a draft without reading, serializing or logging its contents.
        page.userInput()
        return true
    }
}
