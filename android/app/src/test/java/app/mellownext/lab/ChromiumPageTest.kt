package app.mellownext.lab

import android.view.inputmethod.BaseInputConnection
import android.webkit.*
import androidx.activity.ComponentActivity
import app.mellownext.core.*
import kotlinx.coroutines.runBlocking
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
    fun customVideoBelongsOnlyToTheForegroundViewAndReturnsItsCallbackOnce() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.openUrl("", "https://lake.test/film?q=private")
            val tab =
                MobileTab(
                    core.sidebar().rows.single(),
                    Engine.Chromium,
                    { page, action -> page.document.action(core) },
                    { _, _ -> fail() },
                    sites = MobileSites(core.mobileSiteId()),
                )
            val adapter = ChromiumPage(tab) { _, _ -> ServiceWorkerController.getInstance() }
            tab.driver = adapter
            val view = adapter.attach(screen.get()) as WebView
            val chrome = checkNotNull(view.webChromeClient)
            val player = android.view.View(screen.get())
            var exits = 0
            val exit = WebChromeClient.CustomViewCallback { exits++ }
            tab.committed(start.url, true)
            tab.finished(true)
            chrome.onShowCustomView(player, exit)
            assertNull(tab.fullscreen)
            assertEquals(1, exits)
            tab.lifecycle(true, true)
            chrome.onShowCustomView(player, exit)
            assertSame(player, tab.fullscreen?.view)
            assertEquals("https://lake.test", tab.fullscreen?.origin)
            tab.exitFullscreen()
            chrome.onHideCustomView()
            assertNull(tab.fullscreen)
            assertEquals(2, exits)
            chrome.onShowCustomView(player, exit)
            chrome.onHideCustomView()
            assertNull(tab.fullscreen)
            assertEquals(2, exits)
            chrome.onShowCustomView(player, exit)
            tab.lifecycle(false, false)
            assertNull(tab.fullscreen)
            assertEquals(3, exits)
            tab.lifecycle(true, true)
            chrome.onShowCustomView(player, exit)
            tab.destroy()
            assertEquals(4, exits)
        }
        screen.pause().stop().destroy()
    }

    @Test
    fun longPressUsesTheAnchorAndNeverTheImageSource() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.openUrl("", "https://walks.test/")
            val opened = mutableListOf<String>()
            val tab =
                MobileTab(
                    core.sidebar().rows.single(),
                    Engine.Chromium,
                    { page, action -> page.document.action(core) },
                    { _, url -> opened.add(url) },
                    sites = MobileSites(core.mobileSiteId()),
                )
            val adapter = ChromiumPage(tab) { _, _ -> ServiceWorkerController.getInstance() }
            tab.driver = adapter
            val view = adapter.attach(screen.get()) as WebView
            tab.lifecycle(true, true)
            view.webViewClient.onPageStarted(view, start.url, null)
            view.webViewClient.onPageCommitVisible(view, start.url)
            val web = org.robolectric.Shadows.shadowOf(view)
            fun hit(type: Int, raw: String) {
                web.setHitTestResult(
                    org.robolectric.shadows.ShadowWebView.createHitTestResult(type, raw)
                )
            }
            val url = "https://walks.test/next?trail=1#heading"
            hit(WebView.HitTestResult.SRC_ANCHOR_TYPE, url)
            // ShadowView.performLongClick() drops the callback's Boolean.
            val listener = checkNotNull(web.onLongClickListener)
            assertTrue(listener.onLongClick(view))
            assertEquals(url, tab.links.current?.url)
            assertTrue(opened.isEmpty())
            tab.links.reset()
            val chrome = checkNotNull(view.webChromeClient)
            assertFalse(chrome.onCreateWindow(view, false, false, android.os.Message.obtain()))
            assertTrue(opened.isEmpty())
            assertFalse(chrome.onCreateWindow(view, false, true, android.os.Message.obtain()))
            assertEquals(listOf(url), opened)
            hit(WebView.HitTestResult.IMAGE_TYPE, "https://walks.test/photo.jpg")
            listener.onLongClick(view)
            assertNull(tab.links.current)
            hit(WebView.HitTestResult.SRC_IMAGE_ANCHOR_TYPE, "https://walks.test/photo.jpg")
            listener.onLongClick(view)
            assertNull(tab.links.current)
            chrome.onCreateWindow(view, false, true, android.os.Message.obtain())
            assertEquals(listOf(url), opened)
            tab.destroy()
        }
        screen.pause().stop().destroy()
    }

    @Test
    fun fileInputReceivesOnlyPrivateReviewedCopies() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.openUrl("", "https://lake.example/path")
            val tab =
                MobileTab(
                    core.sidebar().rows.single(),
                    Engine.Chromium,
                    { page, action -> page.document.action(core) },
                    { _, _ -> fail() },
                    sites = MobileSites(core.mobileSiteId()),
                )
            val adapter = ChromiumPage(tab) { _, _ -> ServiceWorkerController.getInstance() }
            tab.driver = adapter
            val view = adapter.attach(screen.get()) as WebView
            tab.lifecycle(true, true)
            view.webViewClient.onPageStarted(view, start.url, null)
            view.webViewClient.onPageCommitVisible(view, start.url)
            val chrome = view.webChromeClient!!
            val answers = mutableListOf<Array<android.net.Uri>?>()
            fun request(mode: Int, capture: Boolean = false) {
                val params =
                    object : WebChromeClient.FileChooserParams() {
                        override fun getMode() = mode

                        override fun getAcceptTypes() = arrayOf("text/plain")

                        override fun isCaptureEnabled() = capture

                        override fun getTitle() = "Misleading title"

                        override fun getFilenameHint() = "/my/private/path"

                        override fun createIntent(): android.content.Intent =
                            error("No website-supplied intents")
                    }
                assertTrue(chrome.onShowFileChooser(view, { answers.add(it) }, params))
            }
            val single = WebChromeClient.FileChooserParams.MODE_OPEN
            request(single)
            tab.uploads.userGesture()
            request(single, true)
            request(WebChromeClient.FileChooserParams.MODE_SAVE)
            request(2) // directory
            assertEquals(4, answers.size)
            assertTrue(answers.all { it == null })
            tab.uploads.userGesture()
            request(WebChromeClient.FileChooserParams.MODE_OPEN_MULTIPLE)
            val reviewed = checkNotNull(tab.uploads.current)
            assertEquals("https://lake.example", reviewed.origin)
            assertTrue(reviewed.multiple)
            assertTrue(tab.uploads.choose(reviewed))
            assertTrue(
                runBlocking {
                    tab.uploads.read(reviewed, 2, { folder.newFolder() }) { i ->
                        OpenedFile("Morning $i.txt", 5, "proof".byteInputStream())
                    }
                }
            )
            assertEquals(4, answers.size)
            assertTrue(tab.uploads.share(reviewed))
            val responses = answers.last()!!
            assertEquals(
                listOf("Morning 0.txt", "Morning 1.txt"),
                responses.map { it.lastPathSegment },
            )
            for (file in responses) {
                assertEquals("file", file.scheme)
                assertEquals("proof", java.io.File(file.path!!).readText())
            }
            assertFalse(view.settings.allowContentAccess)
            assertFalse(view.settings.allowFileAccess)
            tab.uploads.userGesture()
            request(single)
            val next = requireNotNull(tab.uploads.current)
            view.webViewClient.onPageStarted(view, start.url, null)
            assertFalse(tab.uploads.share(next))
            assertEquals(6, answers.size)
            assertNull(answers.last())
            tab.destroy()
        }
        screen.pause().stop().destroy()
    }

    @Test
    fun onlyTheActiveSiteCanReceivePromptReplies() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.openUrl("", "https://lake.example/path")
            val tab =
                MobileTab(
                    core.sidebar().rows.single(),
                    Engine.Chromium,
                    { page, action -> page.document.action(core) },
                    { _, _ -> fail() },
                    sites = MobileSites(core.mobileSiteId()),
                )
            val adapter = ChromiumPage(tab) { _, _ -> ServiceWorkerController.getInstance() }
            tab.driver = adapter
            val view = adapter.attach(screen.get()) as WebView
            tab.lifecycle(true, true)
            view.webViewClient.onPageStarted(view, start.url, null)
            view.webViewClient.onPageCommitVisible(view, start.url)
            val chrome = view.webChromeClient!!
            val answers = mutableListOf<String?>()
            fun result(): JsPromptResult {
                // Android's public callback returns this framework-owned object.
                // The constructor lives outside the app SDK.
                val receiver = Class.forName("android.webkit.JsResult\$ResultReceiver")
                val callback =
                    java.lang.reflect.Proxy.newProxyInstance(
                        receiver.classLoader,
                        arrayOf(receiver),
                    ) { _, method, args ->
                        check(method.name == "onJsResultComplete")
                        val result = args[0]
                        answers.add(
                            if (
                                JsResult::class.java.getMethod("getResult").invoke(result)
                                    as Boolean
                            )
                                JsPromptResult::class
                                    .java
                                    .getMethod("getStringResult")
                                    .invoke(result) as String?
                            else null
                        )
                        null
                    }
                return JsPromptResult::class.java.getConstructor(receiver).newInstance(callback)
            }
            val other = result()
            assertTrue(chrome.onJsPrompt(view, "https://elsewhere.test", "Foreign", "", other))
            assertNull(tab.questions.current)
            assertTrue(org.robolectric.Shadows.shadowOf(other).wasCancelled())
            assertTrue(chrome.onJsPrompt(view, start.url, "Lookout", "Hill", result()))
            val pending = checkNotNull(tab.questions.current)
            assertEquals("https://lake.example", pending.text.origin)
            assertTrue(tab.questions.answer(pending, "Ridge"))
            assertFalse(tab.questions.answer(pending, "Late"))
            val hidden = result()
            assertTrue(chrome.onJsPrompt(view, start.url, "Leave?", "", hidden))
            adapter.release(view)
            assertNull(tab.questions.current)
            tab.destroy()
            assertTrue(org.robolectric.Shadows.shadowOf(hidden).wasCancelled())
            assertEquals(listOf("Ridge"), answers)
        }
        screen.pause().stop().destroy()
    }

    // Exercise the real WebViewClient and ServiceWorkerClient against the
    // precise URLs in Mellow Checks. Android controls whether a redirected
    // request ever reaches either callback. Only a device run measures that.
    @Test
    fun pageAndWorkerRecognizeTheFilterTrialPathsWithOrWithoutFetchHeaders() = runBlocking {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val records = StorageRecords(folder.newFolder())
            Session.open(folder.newFolder().path, null).use { session ->
                for (isolated in listOf(false, true)) {
                    filterVisit(session, Engine.Chromium, isolated, records) { tab, id ->
                        val adapter =
                            ChromiumPage(tab) { _, _ -> ServiceWorkerController.getInstance() }
                        tab.driver = adapter
                        val view = adapter.attach(screen.get()) as WebView
                        try {
                            val worker = checkNotNull(ShadowWorkers.client)
                            val origin = tab.url.substringBefore("/case/")
                            for (sendHeaders in listOf(true, false)) {
                                fun request(path: String, dest: String): Resource {
                                    val headers =
                                        if (sendHeaders)
                                            mapOf("sec-fetch-dest" to dest, "Referer" to tab.url)
                                        else emptyMap()
                                    return Resource(origin + path, headers = headers)
                                }
                                fun script(path: String) =
                                    view.webViewClient
                                        .shouldInterceptRequest(view, request(path, "script"))
                                        ?.statusCode
                                fun fetch(path: String) =
                                    worker
                                        .shouldInterceptRequest(request(path, "empty"))
                                        ?.statusCode
                                assertNull(script("/assets/$id/control.js"))
                                assertNull(script("/via/$id"))
                                assertEquals(403, script("/assets/$id/ads/cbr.js"))
                                assertEquals(403, script("/assets/$id/via/ads/cbr.js"))
                                assertNull(fetch("/worker-control/$id"))
                                assertNull(fetch("/worker-via/$id"))
                                assertEquals(403, fetch("/ads/!rotator/$id/direct"))
                                assertEquals(403, fetch("/ads/!rotator/$id/via"))
                            }
                            checkNotNull(session.filterReport(id))
                        } finally {
                            adapter.release(view)
                        }
                    }
                }
            }
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun protectedViewUsesOnlyItsOptedInStoreAndBlocksWorkerTraffic() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { root ->
            val ordinary = MobileSites(root.mobileSiteId())
            val password = "Private site storage test"
            root.createProtected(root.beginProtected(), password).use { core ->
                val key = requireNotNull(core.changeMobileSites(null, true))
                val ref = core.openUrl("", "https://private.test/page")
                core.perform(Action.TAB_ENGINE, ref.id, "Chromium")
                val state = BrowserState(core, profiles = true)
                state.select(ref.id)
                val page = requireNotNull(state.current)
                val adapter =
                    ChromiumPage(page) { _, profile ->
                        assertEquals(MobileSites(key).webView, profile)
                        assertNotEquals(ordinary.webView, profile)
                        ServiceWorkerController.getInstance()
                    }
                page.driver = adapter
                val view = adapter.attach(screen.get()) as WebView
                assertTrue(ShadowWorkers.settings.blockNetworkLoads)
                assertEquals(
                    403,
                    ShadowWorkers.client
                        ?.shouldInterceptRequest(Resource("https://private.test/control.js"))
                        ?.statusCode,
                )
                assertFalse(view.settings.allowContentAccess)
                assertFalse(view.settings.allowFileAccess)
                page.committed(ref.url, true)
                page.lifecycle(true, true)
                assertNull(page.forms.offer)
                assertNull(page.uploads.offer(false) {})
                assertNull(page.questions.offer(QuestionKind.Alert, ref.url, "Hi") {})
                state.close()
                assertFalse(page.alive)
                core.lock()
            }
        }
        screen.pause().stop().destroy()
    }

    @Test
    fun lockingRevokesOldWorkersEvenIfTheSameNamedProfileReopens() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { root ->
            val resource = Resource("https://lake.test/conditions.json")
            val profile = MobileSites(root.mobileSiteId())
            val opened = root.openUrl("", "https://lake.test/")
            val row = root.sidebar().rows.single { it.id == opened.id }
            val scope = MobilePartition("office", profile.webView)
            fun attach(partition: MobilePartition): MobileTab {
                val tab =
                    MobileTab(
                        row,
                        Engine.Chromium,
                        { _, _ -> },
                        { _, _ -> },
                        sites = profile,
                        partition = partition,
                    )
                val page =
                    ChromiumPage(tab) { _, name ->
                        assertEquals(profile.webView, name)
                        ServiceWorkerController.getInstance()
                    }
                tab.driver = page
                page.attach(screen.get())
                return tab
            }
            val first = attach(scope)
            val client = requireNotNull(ShadowWorkers.client)
            val second = attach(scope)
            val other = requireNotNull(ShadowWorkers.client)
            assertFalse(ShadowWorkers.settings.blockNetworkLoads)
            assertNull(client.shouldInterceptRequest(resource))
            first.destroy()
            assertNull(other.shouldInterceptRequest(resource))
            second.destroy()
            scope.close()
            assertTrue(ShadowWorkers.settings.blockNetworkLoads)
            assertEquals(403, client.shouldInterceptRequest(resource)?.statusCode)
            assertEquals(403, other.shouldInterceptRequest(resource)?.statusCode)
            assertTrue(runCatching { attach(scope) }.isFailure)
            val next = MobilePartition("office", profile.webView)
            val tab = attach(next)
            assertFalse(ShadowWorkers.settings.blockNetworkLoads)
            assertNull(ShadowWorkers.client?.shouldInterceptRequest(resource))
            assertEquals(403, client.shouldInterceptRequest(resource)?.statusCode)
            assertEquals(403, other.shouldInterceptRequest(resource)?.statusCode)
            tab.destroy()
            next.close()
        }
        screen.pause().stop().destroy()
    }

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
            val host = view.context as android.content.MutableContextWrapper
            assertSame(screen.get(), host.baseContext)
            adapter.release(view)
            assertSame(screen.get().application, host.baseContext)
            val previous = screen.get()
            screen.recreate()
            assertNotSame(previous, screen.get())
            assertSame(view, adapter.attach(screen.get()))
            assertSame(screen.get(), host.baseContext)
            assertTrue(tab.edited)
            tab.destroy()
            assertSame(screen.get().application, host.baseContext)
        }
        screen.pause().stop().destroy()
    }
}

private class Resource(
    url: String,
    val main: Boolean = false,
    private val headers: Map<String, String> = emptyMap(),
) : WebResourceRequest {
    private val address = android.net.Uri.parse(url)

    override fun getUrl() = address

    override fun getMethod() = "GET"

    override fun hasGesture() = false

    override fun isRedirect() = false

    override fun isForMainFrame() = main

    override fun getRequestHeaders(): Map<String, String> = headers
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

                private var blocked = false

                override fun setBlockNetworkLoads(value: Boolean) {
                    blocked = value
                }

                override fun getBlockNetworkLoads() = blocked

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
