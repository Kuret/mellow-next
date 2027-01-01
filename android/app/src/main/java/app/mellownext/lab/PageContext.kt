package app.mellownext.lab

import android.content.Context
import android.content.MutableContextWrapper
import android.content.res.Configuration
import android.content.res.Resources

/**
 * Carries the system's light or dark setting into a WebView. The system WebView answers
 * prefers-color-scheme from isLightTheme in the theme of its own context. The app theme is always
 * light, and the looks for the sidebar must not change a page.
 */
internal class PageContext(base: Context) : MutableContextWrapper(base) {
    private var source: Resources? = null
    private var night = false
    private var current: Resources.Theme? = null

    override fun getTheme(): Resources.Theme {
        // Look again on each call. An activity keeps its resources and its
        // original theme when it handles a change to dark mode by itself.
        val resources = baseContext.resources
        val dark =
            resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK ==
                Configuration.UI_MODE_NIGHT_YES
        current?.let { if (source === resources && night == dark) return it }
        return resources.newTheme().also {
            it.applyStyle(
                if (dark) android.R.style.Theme_Material_NoActionBar
                else android.R.style.Theme_Material_Light_NoActionBar,
                true,
            )
            source = resources
            night = dark
            current = it
        }
    }
}
