package app.mellownext.lab

import android.webkit.WebView

// Addresses and user agents are controlled by the page. Only use the installed runtime.
internal fun Engine.runtimeVersion(): String? {
    val value =
        when (this) {
            Engine.Gecko -> org.mozilla.geckoview.BuildConfig.MOZ_APP_VERSION
            Engine.Chromium ->
                runCatching { WebView.getCurrentWebViewPackage()?.versionName }.getOrNull()
        }
    return value?.takeIf { versionNumber.matches(it) }
}

private val versionNumber = Regex("[0-9][0-9A-Za-z._+-]{0,62}")

internal fun Engine.runtimeLabel(version: String?) =
    when (this) {
        Engine.Gecko -> if (version == null) "GeckoView" else "GeckoView $version"
        Engine.Chromium -> if (version == null) "Chromium" else "Chromium (WebView $version)"
    }
