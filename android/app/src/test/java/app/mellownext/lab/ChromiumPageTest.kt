package app.mellownext.lab

import android.view.inputmethod.BaseInputConnection
import android.webkit.*
import androidx.activity.ComponentActivity
import app.mellownext.core.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements

@RunWith(BrowserTestRunner::class)
@Config(sdk = [35], shadows = [ShadowWorkers::class])
class ChromiumPageTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun explicitlyAttachedViewSurvivesFolding() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            core.openUrl("", "https://example.test")
            val tab =
                MobileTab(
                    core.sidebar().rows.single(),
                    Engine.Chromium,
                    { page, action -> page.document.action(core) },
                    { _, _ -> fail() },
                    sites = MobileSites(core.mobileSiteId()),
                )
            // The test WebView has no named profiles. Exercise the same
            // binding boundary without loading a real Chromium provider.
            val adapter =
                ChromiumPage(tab) { _, name ->
                    assertEquals(MobileSites(core.mobileSiteId()).webView, name)
                    ServiceWorkerController.getInstance()
                }
            tab.driver = adapter
            val view = adapter.attach(screen.get()) as WebView
            assertFalse(view.settings.allowContentAccess)
            assertFalse(ShadowWorkers.settings.allowContentAccess)
            assertFalse(ShadowWorkers.settings.allowFileAccess)
            assertNotNull(ShadowWorkers.client)
            val client = view.webViewClient
            val script = Resource("https://example.test/ads/cbr.js")
            assertEquals(403, client.shouldInterceptRequest(view, script)?.statusCode)
            assertEquals(403, ShadowWorkers.client?.shouldInterceptRequest(script)?.statusCode)
            assertNull(client.shouldInterceptRequest(view, Resource("https://example.test/app.js")))
            assertNull(
                client.shouldInterceptRequest(
                    view,
                    Resource("https://example.test/ads/cbr.js", true),
                )
            )
            assertTrue(
                cosmeticScript("https://developer.mozilla.org/")!!.contains(".page-layout__banner")
            )
            assertNull(cosmeticScript("file:///data/example"))
            assertFalse(view.settings.allowFileAccess)
            assertEquals(WebSettings.MIXED_CONTENT_NEVER_ALLOW, view.settings.mixedContentMode)
            tab.lifecycle(true, true)
            val editable = BaseInputConnection(view, true).observeInput(tab)!!
            editable.commitText("Draft", 1)
            assertTrue(tab.edited)
            adapter.release(view)
            assertSame(view, adapter.attach(screen.get()))
            tab.destroy()
        }
        screen.pause().stop().destroy()
    }
}

private class Resource(url: String, val main: Boolean = false) : WebResourceRequest {
    private val address = android.net.Uri.parse(url)

    override fun getUrl() = address

    override fun getMethod() = "GET"

    override fun hasGesture() = false

    override fun isRedirect() = false

    override fun isForMainFrame() = main

    override fun getRequestHeaders(): Map<String, String> = emptyMap()
}

// Robolectric doesn't provide a WebView service worker controller.
@Suppress("DEPRECATION")
@Implements(ServiceWorkerController::class)
class ShadowWorkers {
    companion object {
        val settings =
            object : ServiceWorkerWebSettings() {
                var files = true
                var content = true

                override fun setAllowFileAccess(value: Boolean) {
                    files = value
                }

                override fun getAllowFileAccess() = files

                override fun setAllowContentAccess(value: Boolean) {
                    content = value
                }

                override fun getAllowContentAccess() = content

                override fun setBlockNetworkLoads(value: Boolean) {}

                override fun getBlockNetworkLoads() = false

                override fun getCacheMode() = WebSettings.LOAD_DEFAULT

                override fun setCacheMode(value: Int) {}
            }
        var client: ServiceWorkerClient? = null

        @JvmStatic
        @Implementation
        fun getInstance(): ServiceWorkerController =
            object : ServiceWorkerController() {
                override fun getServiceWorkerWebSettings(): ServiceWorkerWebSettings = settings

                override fun setServiceWorkerClient(value: ServiceWorkerClient?) {
                    client = value
                }
            }
    }
}
