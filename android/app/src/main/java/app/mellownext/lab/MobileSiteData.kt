package app.mellownext.lab

import androidx.webkit.ProfileStore
import androidx.webkit.WebStorageCompat
import androidx.webkit.WebViewFeature
import kotlin.coroutines.resume
import kotlinx.coroutines.*

// Only explicit per-profile APIs are safe. The process-wide CookieManager,
// WebStorage and Gecko clearData paths could sign out unrelated Spaces.
internal suspend fun LabApplication.eraseSites(sites: MobileSites, separate: Boolean): Boolean {
    if (!separate) blocker.runtime.storageController.clearDataForSessionContext(sites.gecko)
    // A provider may have been downgraded since this profile was created.
    if (!WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE))
        return !sites.webViewPossible
    val store = ProfileStore.getInstance()
    if (sites.webView !in store.allProfileNames) return true
    try {
        return store.deleteProfile(sites.webView)
    } catch (_: IllegalStateException) {
        // WebView refuses deletion after a profile was loaded. Clear the
        // live store now and retry deleting its directory on next launch.
        if (WebViewFeature.isFeatureSupported(WebViewFeature.DELETE_BROWSING_DATA)) {
            val profile = store.getProfile(sites.webView) ?: return true
            check(profile.name == sites.webView)
            withTimeoutOrNull(10_000) {
                suspendCancellableCoroutine<Unit> { done ->
                    WebStorageCompat.deleteBrowsingData(profile.webStorage) {
                        if (done.isActive) done.resume(Unit)
                    }
                }
            }
        }
        return false
    }
}
