package app.mellownext.lab

import android.content.Context
import android.os.Build
import android.util.SparseArray
import android.view.ViewStructure
import android.view.autofill.AutofillValue
import android.webkit.WebView
import org.mozilla.geckoview.GeckoView

// Both engines use virtual child nodes. A provider response may arrive after
// another document has taken over the same Android view. Keep the engine's
// original domain and field metadata intact whenever access is enabled.
internal open class GeckoSurface
@JvmOverloads
constructor(
    context: Context,
    private val forms: PageAutofill? = null,
) : GeckoView(context) {
    init {
        excludeForms()
        setAutofillEnabled(false)
    }

    override fun dispatchProvideAutofillStructure(structure: ViewStructure, flags: Int) {
        if (forms?.available(this) == true) super.dispatchProvideAutofillStructure(structure, flags)
    }

    override fun onProvideAutofillVirtualStructure(structure: ViewStructure, flags: Int) {
        if (forms?.provide(this) == true) super.onProvideAutofillVirtualStructure(structure, flags)
    }

    override fun isVisibleToUserForAutofill(virtualId: Int): Boolean =
        forms?.available(this) == true && super.isVisibleToUserForAutofill(virtualId)

    override fun autofill(values: SparseArray<AutofillValue>) {
        if (forms?.accept(this) == true) super.autofill(values)
    }
}

internal open class ChromiumSurface
@JvmOverloads
constructor(
    context: Context,
    private val forms: PageAutofill? = null,
) : WebView(context) {
    init {
        excludeForms()
    }

    override fun dispatchProvideAutofillStructure(structure: ViewStructure, flags: Int) {
        if (forms?.available(this) == true) super.dispatchProvideAutofillStructure(structure, flags)
    }

    override fun onProvideAutofillVirtualStructure(structure: ViewStructure, flags: Int) {
        if (forms?.provide(this) == true) super.onProvideAutofillVirtualStructure(structure, flags)
    }

    override fun isVisibleToUserForAutofill(virtualId: Int): Boolean =
        forms?.available(this) == true &&
            Build.VERSION.SDK_INT >= 28 &&
            super.isVisibleToUserForAutofill(virtualId)

    override fun autofill(values: SparseArray<AutofillValue>) {
        if (forms?.accept(this) == true) super.autofill(values)
    }
}
