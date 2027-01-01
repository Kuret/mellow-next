package app.mellownext.lab

import android.annotation.SuppressLint
import android.app.ActivityManager
import android.graphics.Bitmap
import android.graphics.Color
import android.view.KeyEvent
import android.view.inputmethod.BaseInputConnection
import android.webkit.*
import androidx.activity.ComponentActivity
import androidx.webkit.BackForwardCacheSettings
import androidx.webkit.Navigation
import androidx.webkit.NavigationListener
import androidx.webkit.Page
import androidx.webkit.WebSettingsCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import androidx.webkit.internal.WebSettingsAdapter
import app.mellownext.core.*
import java.lang.reflect.InvocationHandler
import java.util.concurrent.Callable
import java.util.concurrent.Executor
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadow.api.Shadow

@RunWith(BrowserTestRunner::class)
@Config(
    sdk = [35],
    shadows =
        [
            ShadowWorkers::class,
            ShadowWebViewFeature::class,
            ShadowWebViewCompat::class,
            ShadowWebSettingsCompat::class,
            ShadowBackForwardCacheSettings::class,
            ShadowComparisonChannel::class,
        ],
)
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
                    filter = openFilter(),
                )
            val adapter = ChromiumPage(tab, Dispatchers.Unconfined) { _, _ -> ServiceWorkerController.getInstance() }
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
                    filter = openFilter(),
                )
            val adapter = ChromiumPage(tab, Dispatchers.Unconfined) { _, _ -> ServiceWorkerController.getInstance() }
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
                    filter = openFilter(),
                )
            val adapter = ChromiumPage(tab, Dispatchers.Unconfined) { _, _ -> ServiceWorkerController.getInstance() }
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
                    filter = openFilter(),
                )
            val adapter = ChromiumPage(tab, Dispatchers.Unconfined) { _, _ -> ServiceWorkerController.getInstance() }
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
                    val filters =
                        Filters(
                            CoroutineScope(Dispatchers.Unconfined),
                            { FilterFolders(folder.root, folder.root) },
                            { _, _ -> TestFilters({ url, _ -> "/ads/" in url }) },
                            Dispatchers.Unconfined,
                        )
                    filterVisit(session, Engine.Chromium, isolated, records, filters) { tab, id ->
                        val adapter =
                            ChromiumPage(tab, Dispatchers.Unconfined) { _, _ -> ServiceWorkerController.getInstance() }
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
                state.filters = TestFilters().opened()
                state.select(ref.id)
                val page = requireNotNull(state.current)
                val adapter =
                    ChromiumPage(page, Dispatchers.Unconfined) { _, profile ->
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
            val scope = MobilePartition("office", profile)
            fun attach(partition: MobilePartition): MobileTab {
                val tab =
                    MobileTab(
                        row,
                        Engine.Chromium,
                        { _, _ -> },
                        { _, _ -> },
                        sites = profile,
                        partition = partition,
                        filter = openFilter(),
                    )
                val page =
                    ChromiumPage(tab, Dispatchers.Unconfined) { _, name ->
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
            val next = MobilePartition("office", profile)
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
                    filter = openFilter(),
                )
            // The test WebView has no named profiles. Exercise the same
            // binding boundary without loading a real Chromium provider.
            val adapter =
                ChromiumPage(tab, Dispatchers.Unconfined) { _, name ->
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

    private fun withNavigationListener(block: () -> Unit) =
        withFeatures(setOf(WebViewFeature.NAVIGATION_LISTENER), block)

    private fun withFeatures(features: Set<String>, block: () -> Unit) {
        ShadowWebViewFeature.supported = features
        ShadowWebViewCompat.listeners.clear()
        ShadowWebSettingsCompat.caches.clear()
        try {
            block()
        } finally {
            ShadowWebViewFeature.supported = emptySet()
            ShadowWebViewCompat.listeners.clear()
            ShadowWebSettingsCompat.caches.clear()
        }
    }

    /** The history cache settings that a newly created view received, if any. */
    private fun historyCache(
        features: Set<String> = historyFeatures,
        lowRam: Boolean = false,
        lowMemory: Boolean = false,
        open: (Row, MobileSites) -> MobileTab = { row, sites -> cacheTab(row, sites) },
    ): HistoryCache? {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        var result: HistoryCache? = null
        try {
            val manager = screen.get().getSystemService(ActivityManager::class.java)
            org.robolectric.Shadows.shadowOf(manager).apply {
                setIsLowRamDevice(lowRam)
                setMemoryInfo(ActivityManager.MemoryInfo().also { it.lowMemory = lowMemory })
            }
            withFeatures(features) {
                Session.open(folder.newFolder().path, null).use { core ->
                    core.openUrl("", "https://lake.test/")
                    val tab = open(core.sidebar().rows.single(), MobileSites(core.mobileSiteId()))
                    val adapter =
                        ChromiumPage(tab, Dispatchers.Unconfined) { _, _ -> ServiceWorkerController.getInstance() }
                    tab.driver = adapter
                    val view = adapter.attach(screen.get()) as WebView
                    assertEquals(
                        WebViewFeature.NAVIGATION_LISTENER in features,
                        view in ShadowWebViewCompat.listeners,
                    )
                    result = ShadowWebSettingsCompat.caches[view.settings]
                    tab.destroy()
                }
            }
        } finally {
            screen.pause().stop().destroy()
        }
        return result
    }

    private fun cacheTab(
        row: Row,
        sites: MobileSites?,
        partition: MobilePartition? = null,
        comparison: ComparisonChannel? = null,
    ) =
        MobileTab(
            row,
            Engine.Chromium,
            { _, _ -> },
            { _, _ -> },
            sites = sites,
            filter = openFilter(),
            partition = partition,
            comparison = comparison,
        )

    @Test
    fun ordinaryTabKeepsTwoPagesForAMinuteIncludingForwardEntries() {
        assertEquals(
            HistoryCache(enabled = true, pages = 2, seconds = 60, forward = true),
            historyCache(),
        )
    }

    @Test
    fun historyCacheStaysOffUnlessTheProviderSupportsEveryPart() {
        for (missing in historyFeatures) {
            assertNotEquals(missing, true, historyCache(historyFeatures - missing)?.enabled)
        }
        assertNotEquals(true, historyCache(emptySet())?.enabled)
    }

    @Test
    fun historyCacheStaysOffWhenMemoryIsScarce() {
        assertNotEquals("low RAM device", true, historyCache(lowRam = true)?.enabled)
        assertNotEquals("low memory", true, historyCache(lowMemory = true)?.enabled)
    }

    @Test
    fun historyCacheStaysOffForIsolatedProtectedAndComparisonTabs() {
        val isolated = historyCache { row, sites ->
            cacheTab(row, sites, MobilePartition("office", sites))
        }
        assertNotEquals("isolated", true, isolated?.enabled)
        val vault = historyCache { row, sites ->
            cacheTab(row, null, MobilePartition("vault", sites, protectedSpace = true))
        }
        assertNotEquals("protected", true, vault?.enabled)
        val comparison = historyCache { row, sites ->
            cacheTab(
                row,
                sites,
                comparison = ComparisonChannel(object : ComparisonEvents {}),
            )
        }
        assertNotEquals("comparison", true, comparison?.enabled)
    }

    private fun loadPage(
        view: WebView,
        listener: NavigationListener,
        url: String,
        page: SyntheticPage,
        initiatedByPage: Boolean,
    ) {
        org.robolectric.Shadows.shadowOf(view).pushEntryToHistory(url)
        val nav = syntheticNavigation(url, page, wasInitiatedByPage = initiatedByPage)
        listener.onNavigationStarted(nav)
        if (initiatedByPage) {
            view.webViewClient.shouldInterceptRequest(view, Resource(url, main = true))
        }
        listener.onNavigationCompleted(nav)
        view.webViewClient.onPageStarted(view, url, null)
        view.webViewClient.onPageCommitVisible(view, url)
        view.webViewClient.doUpdateVisitedHistory(view, url, false)
        view.webViewClient.onPageFinished(view, url)
    }

    @Test
    fun backToCachedEditedPageRestoresStateAndCoreDirtyWithoutPageFinished() =
        withNavigationListener {
            val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            try {
                Session.open(folder.newFolder().path, null).use { core ->
                    val urlA = "https://draft.test/form"
                    val urlB = "https://clean.test/article"
                    val start = core.openUrl("", urlA)
                    val tab =
                        MobileTab(
                            core.sidebar().rows.single(),
                            Engine.Chromium,
                            { page, action -> page.document.action(core) },
                            { _, _ -> fail() },
                            sites = MobileSites(core.mobileSiteId()),
                            filter = openFilter(),
                        )
                    val adapter =
                        ChromiumPage(tab, Dispatchers.Unconfined) { _, _ -> ServiceWorkerController.getInstance() }
                    tab.driver = adapter
                    val view = adapter.attach(screen.get()) as WebView
                    val listener = requireNotNull(ShadowWebViewCompat.listeners[view])
                    tab.lifecycle(true, true)

                    val pageA = SyntheticPage(urlA)
                    loadPage(view, listener, urlA, pageA, initiatedByPage = false)
                    assertFalse(tab.loading)
                    assertEquals("https://draft.test", tab.activeOrigin)
                    assertFalse(tab.edited)
                    assertFalse(tab.localResult)

                    view.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DEL))
                    assertTrue(tab.edited)

                    val pageB = SyntheticPage(urlB)
                    loadPage(view, listener, urlB, pageB, initiatedByPage = true)
                    assertFalse(tab.loading)
                    assertEquals("https://clean.test", tab.activeOrigin)
                    assertFalse(tab.edited)
                    assertFalse(tab.localResult)
                    assertTrue(tab.back)
                    assertFalse(tab.forward)

                    // BFCache hit back to the exact Page A: onPageStarted +
                    // doUpdateVisitedHistory, with no onPageFinished.
                    adapter.back()
                    val restore = syntheticNavigation(urlA, pageA, history = true, back = true)
                    listener.onNavigationStarted(restore)
                    listener.onNavigationCompleted(restore)
                    view.webViewClient.onPageStarted(view, urlA, null)
                    view.webViewClient.doUpdateVisitedHistory(view, urlA, false)

                    assertFalse(tab.loading)
                    assertEquals(urlA, tab.url)
                    assertEquals("https://draft.test", tab.activeOrigin)
                    assertTrue(tab.edited)
                    assertFalse(tab.localResult)
                    assertFalse(tab.back)
                    assertTrue(tab.forward)

                    core.closeTab(start.id)
                    assertEquals(Change.PRESERVE, tab.document.change(core))
                    tab.destroy()
                }
            } finally {
                screen.pause().stop().destroy()
            }
        }

    @Test
    fun backToCachedUneditedPageFinishesWithoutPageFinishedAndStaysClean() =
        withNavigationListener {
            val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            try {
                Session.open(folder.newFolder().path, null).use { core ->
                    val urlA = "https://draft.test/form"
                    val urlB = "https://clean.test/article"
                    val start = core.openUrl("", urlA)
                    val tab =
                        MobileTab(
                            core.sidebar().rows.single(),
                            Engine.Chromium,
                            { page, action -> page.document.action(core) },
                            { _, _ -> fail() },
                            sites = MobileSites(core.mobileSiteId()),
                            filter = openFilter(),
                        )
                    val adapter =
                        ChromiumPage(tab, Dispatchers.Unconfined) { _, _ -> ServiceWorkerController.getInstance() }
                    tab.driver = adapter
                    val view = adapter.attach(screen.get()) as WebView
                    val listener = requireNotNull(ShadowWebViewCompat.listeners[view])
                    tab.lifecycle(true, true)

                    val pageA = SyntheticPage(urlA)
                    loadPage(view, listener, urlA, pageA, initiatedByPage = false)
                    assertFalse(tab.edited)

                    val pageB = SyntheticPage(urlB)
                    loadPage(view, listener, urlB, pageB, initiatedByPage = true)
                    assertEquals("https://clean.test", tab.activeOrigin)

                    adapter.back()
                    val restore = syntheticNavigation(urlA, pageA, history = true, back = true)
                    listener.onNavigationStarted(restore)
                    listener.onNavigationCompleted(restore)
                    view.webViewClient.onPageStarted(view, urlA, null)
                    view.webViewClient.doUpdateVisitedHistory(view, urlA, false)

                    assertFalse(tab.loading)
                    assertEquals(urlA, tab.url)
                    assertEquals("https://draft.test", tab.activeOrigin)
                    assertFalse(tab.edited)
                    assertFalse(tab.localResult)

                    core.closeTab(start.id)
                    assertEquals(Change.RETIRE, tab.document.change(core))
                    tab.destroy()
                }
            } finally {
                screen.pause().stop().destroy()
            }
        }

    @Test
    fun backAfterDeletedCachedPageWaitsForPageFinishedAndDoesNotRestoreEdited() =
        withNavigationListener {
            val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            try {
                Session.open(folder.newFolder().path, null).use { core ->
                    val urlA = "https://draft.test/form"
                    val urlB = "https://clean.test/article"
                    val start = core.openUrl("", urlA)
                    val tab =
                        MobileTab(
                            core.sidebar().rows.single(),
                            Engine.Chromium,
                            { page, action -> page.document.action(core) },
                            { _, _ -> fail() },
                            sites = MobileSites(core.mobileSiteId()),
                            filter = openFilter(),
                        )
                    val adapter =
                        ChromiumPage(tab, Dispatchers.Unconfined) { _, _ -> ServiceWorkerController.getInstance() }
                    tab.driver = adapter
                    val view = adapter.attach(screen.get()) as WebView
                    val listener = requireNotNull(ShadowWebViewCompat.listeners[view])
                    tab.lifecycle(true, true)

                    val pageA = SyntheticPage(urlA)
                    loadPage(view, listener, urlA, pageA, initiatedByPage = false)
                    view.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DEL))
                    assertTrue(tab.edited)

                    val pageB = SyntheticPage(urlB)
                    loadPage(view, listener, urlB, pageB, initiatedByPage = true)
                    assertFalse(tab.edited)

                    // Evict Page A from BFCache so Back becomes a fresh reload.
                    listener.onPageDeleted(pageA.page)

                    adapter.back()
                    val pageA2 = SyntheticPage(urlA)
                    val reload = syntheticNavigation(urlA, pageA2, history = true, back = true)
                    listener.onNavigationStarted(reload)
                    view.webViewClient.shouldInterceptRequest(view, Resource(urlA, main = true))
                    listener.onNavigationCompleted(reload)
                    view.webViewClient.onPageStarted(view, urlA, null)
                    view.webViewClient.doUpdateVisitedHistory(view, urlA, false)

                    assertTrue(tab.loading)
                    assertNull(tab.activeOrigin)
                    assertFalse(tab.edited)

                    view.webViewClient.onPageFinished(view, urlA)
                    assertFalse(tab.loading)
                    assertEquals(urlA, tab.url)
                    assertEquals("https://draft.test", tab.activeOrigin)
                    assertFalse(tab.edited)
                    assertFalse(tab.localResult)

                    core.closeTab(start.id)
                    assertEquals(Change.RETIRE, tab.document.change(core))
                    tab.destroy()
                }
            } finally {
                screen.pause().stop().destroy()
            }
        }

    @Test
    fun pageInitiatedBackToACachedPageTurnsAutofillOff() = withNavigationListener {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            Session.open(folder.newFolder().path, null).use { core ->
                val login = "https://lake.test/login"
                core.openUrl("", login)
                val tab =
                    MobileTab(
                        core.sidebar().rows.single(),
                        Engine.Chromium,
                        { page, action -> page.document.action(core) },
                        { _, _ -> fail() },
                        sites = MobileSites(core.mobileSiteId()),
                        filter = openFilter(),
                        accessOwner = { true },
                    )
                val adapter = ChromiumPage(tab, Dispatchers.Unconfined) { _, _ -> ServiceWorkerController.getInstance() }
                tab.driver = adapter
                val view = adapter.attach(screen.get()) as WebView
                val listener = requireNotNull(ShadowWebViewCompat.listeners[view])
                val forms = tab.forms
                forms.scope = { unconfigured }
                tab.lifecycle(true, true)
                fun approve(): FormOffer {
                    val offer = requireNotNull(forms.offer)
                    assertTrue(forms.approve(offer))
                    assertEquals(
                        android.view.View.IMPORTANT_FOR_AUTOFILL_YES,
                        view.importantForAutofill,
                    )
                    return offer
                }
                fun checkOff(vararg old: FormOffer) {
                    assertFalse(forms.approved)
                    assertEquals(
                        android.view.View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS,
                        view.importantForAutofill,
                    )
                    // The page can be reviewed again, but no earlier review applies.
                    assertNotNull(forms.offer)
                    for (offer in old) assertFalse(forms.approve(offer))
                }

                val cached = SyntheticPage(login)
                loadPage(view, listener, login, cached, initiatedByPage = false)
                // The second visit opens another document at the same address.
                for (next in listOf("https://lake.test/next", login)) {
                    val first = approve()
                    loadPage(view, listener, next, SyntheticPage(next), initiatedByPage = true)
                    checkOff(first)
                    val second = approve()

                    // history.back() never passes through the browser's Back button.
                    view.goBack()
                    val restore = syntheticNavigation(login, cached, history = true, back = true)
                    listener.onNavigationStarted(restore)
                    listener.onNavigationCompleted(restore)
                    view.webViewClient.doUpdateVisitedHistory(view, login, false)
                    assertEquals(login, tab.url)
                    assertFalse(tab.loading)
                    checkOff(first, second)
                }
                tab.destroy()
            }
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun backToCachedPageShowsItsOwnIconAndNeverALateOne() =
        withNavigationListener {
            val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            try {
                Session.open(folder.newFolder().path, null).use { core ->
                    val urlA = "https://draft.test/form"
                    val urlB = "https://clean.test/article"
                    val urlC = "https://clean.test/next"
                    val urlD = "https://other.test/last"
                    core.openUrl("", urlA)
                    val tab =
                        MobileTab(
                            core.sidebar().rows.single(),
                            Engine.Chromium,
                            { page, action -> page.document.action(core) },
                            { _, _ -> fail() },
                            sites = MobileSites(core.mobileSiteId()),
                            filter = openFilter(),
                        )
                    val adapter =
                        ChromiumPage(tab, Dispatchers.Unconfined) { _, _ -> ServiceWorkerController.getInstance() }
                    tab.driver = adapter
                    val view = adapter.attach(screen.get()) as WebView
                    val listener = requireNotNull(ShadowWebViewCompat.listeners[view])
                    val chrome = checkNotNull(view.webChromeClient)
                    tab.lifecycle(true, true)

                    val own = Color.rgb(0x10, 0x20, 0x30)
                    val other = Color.rgb(0x70, 0x60, 0x50)
                    fun deliver(color: Int) =
                        chrome.onReceivedIcon(
                            view,
                            Bitmap.createBitmap(2, 2, Bitmap.Config.ARGB_8888).apply {
                                eraseColor(color)
                            },
                        )
                    // A cache hit: onPageStarted and doUpdateVisitedHistory, and
                    // no onReceivedIcon for the page that returns.
                    fun returnTo(url: String, page: SyntheticPage) {
                        adapter.back()
                        val restore = syntheticNavigation(url, page, history = true, back = true)
                        listener.onNavigationStarted(restore)
                        listener.onNavigationCompleted(restore)
                        view.webViewClient.onPageStarted(view, url, null)
                        view.webViewClient.doUpdateVisitedHistory(view, url, false)
                        assertEquals(url, tab.url)
                        assertFalse(tab.loading)
                    }

                    val pageA = SyntheticPage(urlA)
                    loadPage(view, listener, urlA, pageA, initiatedByPage = false)
                    deliver(own)
                    assertEquals(own, tab.icon?.getPixel(0, 0))
                    val saved = core.savedIcons().single().bgra

                    // The user leaves B before its icon arrives.
                    val pageB = SyntheticPage(urlB)
                    loadPage(view, listener, urlB, pageB, initiatedByPage = true)
                    assertNull(tab.icon)
                    assertTrue(core.savedIcons().isEmpty())

                    returnTo(urlA, pageA)
                    assertEquals(own, tab.icon?.getPixel(0, 0))
                    assertArrayEquals(saved, core.savedIcons().single().bgra)
                    deliver(other)
                    assertEquals(own, tab.icon?.getPixel(0, 0))
                    assertArrayEquals(saved, core.savedIcons().single().bgra)

                    // C also leaves without an icon. D still receives its own.
                    val pageC = SyntheticPage(urlC)
                    loadPage(view, listener, urlC, pageC, initiatedByPage = true)
                    listener.onPageDeleted(pageB.page)
                    assertNull(tab.icon)
                    loadPage(view, listener, urlD, SyntheticPage(urlD), initiatedByPage = true)
                    deliver(other)
                    assertEquals(other, tab.icon?.getPixel(0, 0))

                    // Back on C, the only icon that can still arrive is D’s.
                    returnTo(urlC, pageC)
                    assertNull(tab.icon)
                    deliver(other)
                    assertNull(tab.icon)
                    assertTrue(core.savedIcons().isEmpty())
                    tab.destroy()
                }
            } finally {
                screen.pause().stop().destroy()
            }
        }
}

private val historyFeatures =
    setOf(
        WebViewFeature.NAVIGATION_LISTENER,
        WebViewFeature.BACK_FORWARD_CACHE,
        WebViewFeature.BACK_FORWARD_CACHE_SETTINGS_EXPERIMENTAL_V3,
        WebViewFeature.BACK_FORWARD_CACHE_SETTINGS_EXPERIMENTAL_V4,
    )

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

@Implements(WebViewFeature::class)
class ShadowWebViewFeature {
    companion object {
        var supported = emptySet<String>()

        @JvmStatic
        @Implementation
        fun isFeatureSupported(feature: String): Boolean = feature in supported

        // The real setters throw this too when the provider lacks the feature.
        fun require(feature: String) {
            if (feature !in supported) throw UnsupportedOperationException(feature)
        }
    }
}

data class HistoryCache(
    var enabled: Boolean = false,
    var pages: Int? = null,
    var seconds: Long? = null,
    var forward: Boolean? = null,
)

@SuppressLint("RestrictedApi")
@Implements(WebSettingsCompat::class)
class ShadowWebSettingsCompat {
    companion object {
        val caches = linkedMapOf<WebSettings, HistoryCache>()

        @JvmStatic
        @Implementation
        fun setBackForwardCacheEnabled(settings: WebSettings, enabled: Boolean) {
            ShadowWebViewFeature.require(WebViewFeature.BACK_FORWARD_CACHE)
            caches.getOrPut(settings) { HistoryCache() }.enabled = enabled
        }

        @JvmStatic
        @Implementation
        fun getBackForwardCacheSettings(settings: WebSettings): BackForwardCacheSettings {
            ShadowWebViewFeature.require(WebViewFeature.BACK_FORWARD_CACHE_SETTINGS_EXPERIMENTAL_V3)
            // Robolectric has no provider adapter. The shadow handles each setter instead.
            val result =
                Shadow.newInstance(
                    BackForwardCacheSettings::class.java,
                    arrayOf<Class<*>>(WebSettingsAdapter::class.java),
                    arrayOf<Any?>(null),
                )
            Shadow.extract<ShadowBackForwardCacheSettings>(result).cache =
                caches.getOrPut(settings) { HistoryCache() }
            return result
        }
    }
}

@Implements(BackForwardCacheSettings::class)
class ShadowBackForwardCacheSettings {
    lateinit var cache: HistoryCache

    @Implementation
    fun setMaxPagesInCache(value: Int) {
        ShadowWebViewFeature.require(WebViewFeature.BACK_FORWARD_CACHE_SETTINGS_EXPERIMENTAL_V3)
        cache.pages = value
    }

    @Implementation
    fun setTimeoutSeconds(value: Long) {
        ShadowWebViewFeature.require(WebViewFeature.BACK_FORWARD_CACHE_SETTINGS_EXPERIMENTAL_V3)
        cache.seconds = value
    }

    @Implementation
    fun setKeepForwardEntriesEnabled(value: Boolean) {
        ShadowWebViewFeature.require(WebViewFeature.BACK_FORWARD_CACHE_SETTINGS_EXPERIMENTAL_V4)
        cache.forward = value
    }
}

// The real channel needs an isolated JavaScript world, which Robolectric lacks. Without this,
// creating a comparison view would fail before it reached the history cache settings.
@Implements(ComparisonChannel::class)
internal class ShadowComparisonChannel {
    @Implementation fun install(view: WebView) {}
}

@Implements(WebViewCompat::class)
class ShadowWebViewCompat {
    companion object {
        val listeners = linkedMapOf<WebView, NavigationListener>()

        @JvmStatic
        @Implementation
        fun addNavigationListener(view: WebView, listener: NavigationListener) {
            listeners[view] = listener
        }

        @JvmStatic
        @Implementation
        fun addNavigationListener(
            view: WebView,
            executor: Executor,
            listener: NavigationListener,
        ) {
            listeners[view] = listener
        }
    }
}

@SuppressLint("RestrictedApi")
private class SyntheticPage(private val url: String) {
    private var peer: Any? = null

    val handler: InvocationHandler = InvocationHandler { proxy, method, args ->
        when (method.name) {
            "getOrCreatePeer" -> {
                val existing = peer
                if (existing != null) existing
                else (args!![0] as Callable<*>).call().also { peer = it }
            }
            "getUrl" -> url
            "hashCode" -> System.identityHashCode(proxy)
            "equals" -> proxy === args?.firstOrNull()
            "toString" -> "SyntheticPage($url)"
            else -> throw UnsupportedOperationException(method.name)
        }
    }

    val page: Page
        get() = Page.forInvocationHandler(handler)
}

@SuppressLint("RestrictedApi")
private fun syntheticNavigation(
    url: String,
    page: SyntheticPage?,
    wasInitiatedByPage: Boolean = false,
    sameDocument: Boolean = false,
    reload: Boolean = false,
    history: Boolean = false,
    restore: Boolean = false,
    back: Boolean = false,
    forward: Boolean = false,
    didCommit: Boolean = true,
    didCommitErrorPage: Boolean = false,
    statusCode: Int = 200,
): Navigation {
    var peer: Any? = null
    val handler = InvocationHandler { proxy, method, args ->
        when (method.name) {
            "getOrCreatePeer" -> {
                val existing = peer
                if (existing != null) existing
                else (args!![0] as Callable<*>).call().also { peer = it }
            }
            "getUrl" -> url
            "wasInitiatedByPage" -> wasInitiatedByPage
            "isSameDocument" -> sameDocument
            "isReload" -> reload
            "isHistory" -> history
            "isRestore" -> restore
            "isBack" -> back
            "isForward" -> forward
            "didCommit" -> didCommit
            "didCommitErrorPage" -> didCommitErrorPage
            "getStatusCode" -> statusCode
            "getPage" -> page?.handler
            "getWebResourceError" -> null
            "getResponseHeaders" -> emptyMap<String, String>()
            "hashCode" -> System.identityHashCode(proxy)
            "equals" -> proxy === args?.firstOrNull()
            "toString" -> "SyntheticNavigation($url)"
            else -> throw UnsupportedOperationException(method.name)
        }
    }
    return Navigation.forInvocationHandler(handler)
}
