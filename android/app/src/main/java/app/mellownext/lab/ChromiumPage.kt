package app.mellownext.lab

import android.annotation.SuppressLint
import android.app.ActivityManager
import android.content.ComponentCallbacks
import android.content.Context
import android.content.MutableContextWrapper
import android.content.res.Configuration
import android.graphics.Bitmap
import android.net.Uri
import android.net.http.SslError
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.Message
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.webkit.*
import androidx.webkit.NavigationListener
import androidx.webkit.WebSettingsCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import app.mellownext.core.MobileVerdict
import app.mellownext.core.webAddress
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.StateFlow

/**
 * All tabs of a WebView profile share one service worker. It names no page, so its own site decides
 * instead. This holds no tab and no session, only the way to ask whether that Space is still open.
 */
private class WorkerFilter(
    private val access: WorkerNetwork?,
    private val state: StateFlow<FilterState>,
    private val space: String,
) : ServiceWorkerClient() {
    override fun shouldInterceptRequest(request: WebResourceRequest): WebResourceResponse? {
        val open = state.value as? FilterState.Open
        if (access?.blocked == true || open == null) return blockedResponse()
        val source = request.header("Referer") ?: request.header("Origin").orEmpty()
        return runCatching {
            open.filters.check(
                space,
                request.url.toString(),
                source,
                source,
                request.kind(),
                request.method,
            )
        }
            .getOrElse { MobileVerdict.Block }
            .response()
    }
}

private fun attachProfile(
    view: WebView,
    name: String,
    sites: MobileSites?,
): ServiceWorkerController {
    if (WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)) {
        WebViewCompat.setProfile(view, name)
        val profile = WebViewCompat.getProfile(view)
        check(profile.name == name)
        if (sites != null && !sites.testing && sites.webViewPossible) {
            sites.bindCookies(name, profile.cookieManager::flush)
        }
        return profile.serviceWorkerController
    }
    throw UnsupportedOperationException()
}

internal val MobileTab.ordinaryWebView: Boolean
    get() =
        privateContext == null && partition == null && comparison == null && sites?.testing == false

internal const val HISTORY_PAGES = 2

// A cached document can only keep its own sharing and edit decisions when the
// native navigation listener identifies it. Call after registering that listener.
// WebKit 1.18 checks both experimental versions at runtime, but omits
// those constants from the WebViewSupportFeature list used by lint.
@SuppressLint("WrongConstant")
@androidx.annotation.OptIn(WebSettingsCompat.ExperimentalBackForwardCacheSettings::class)
private fun enableHistoryCache(view: WebView) {
    if (!WebViewFeature.isFeatureSupported(WebViewFeature.BACK_FORWARD_CACHE)) return
    if (
        !WebViewFeature.isFeatureSupported(
            WebViewFeature.BACK_FORWARD_CACHE_SETTINGS_EXPERIMENTAL_V3
        )
    )
        return
    if (
        !WebViewFeature.isFeatureSupported(
            WebViewFeature.BACK_FORWARD_CACHE_SETTINGS_EXPERIMENTAL_V4
        )
    )
        return
    val manager = view.context.getSystemService(ActivityManager::class.java) ?: return
    if (
        manager.isLowRamDevice ||
            ActivityManager.MemoryInfo().also(manager::getMemoryInfo).lowMemory
    )
        return
    val settings = view.settings
    try {
        WebSettingsCompat.getBackForwardCacheSettings(settings).apply {
            maxPagesInCache = HISTORY_PAGES
            timeoutSeconds = 60L
            isKeepForwardEntriesEnabled = true
        }
        WebSettingsCompat.setBackForwardCacheEnabled(settings, true)
    } catch (_: UnsupportedOperationException) {
        // A provider can reject an experimental setting even after advertising it.
        runCatching { WebSettingsCompat.setBackForwardCacheEnabled(settings, false) }
    }
}

@SuppressLint("SetJavaScriptEnabled")
internal class ChromiumPage(
    private val page: MobileTab,
    private val io: CoroutineDispatcher = Dispatchers.IO,
    private val attach: (WebView, String) -> ServiceWorkerController = { view, name ->
        attachProfile(view, name, page.sites ?: page.partition?.store)
    },
) : NativePage {
    private val protectedProfile = page.partition?.protectedSpace == true
    private val profile =
        if (protectedProfile) {
            require(page.sites == null)
            requireNotNull(page.partition?.profile)
        } else requireNotNull(page.sites).webView

    init {
        require(
            page.privateContext == null &&
                (page.partition == null || page.partition.profile == profile)
        )
    }

    private val handler by lazy { Handler(Looper.getMainLooper()) }
    private val work = SupervisorJob()
    private val scope by lazy { CoroutineScope(work + Dispatchers.Main.immediate) }
    private val filter =
        ChromiumFilter(page.filter, io, { handler.postDelayed(it, 250) }) { url ->
            handler.post { stopped(url) }
        }
    private val styles by lazy { ChromiumStyles(filter, scope) }
    private var styled = false
    private val firstLoad = FirstLoad(page.url, ::load)
    private var browser: WebView? = null
    private var window: MutableContextWrapper? = null
    private var application: Context? = null

    // WebView looks up the theme again after a configuration change. A
    // parked tab has no window to receive one from.
    private val colors =
        object : ComponentCallbacks {
            override fun onConfigurationChanged(newConfig: Configuration) {
                browser?.takeIf { !it.isAttachedToWindow }?.dispatchConfigurationChanged(newConfig)
            }

            @Deprecated("Deprecated in Java") override fun onLowMemory() {}
        }
    private val requests = NavigationPolicy()
    private lateinit var locations: ChromiumLocation
    private var committed: String? = null
    private var closed = false
    private var visible = false
    private val edits = ChromiumEdits(page, live = { !closed && browser === it })

    override val canMute: Boolean
        get() = WebViewFeature.isFeatureSupported(WebViewFeature.MUTE_AUDIO)

    override fun muteOutput(muted: Boolean) {
        val view = browser ?: return
        if (!closed && WebViewFeature.isFeatureSupported(WebViewFeature.MUTE_AUDIO))
            WebViewCompat.setAudioMuted(view, muted)
    }

    private fun configureWorkers(workers: ServiceWorkerController) {
        workers.serviceWorkerWebSettings.allowFileAccess = false
        workers.serviceWorkerWebSettings.allowContentAccess = false
        val access = page.partition?.workers
        val settings = workers.serviceWorkerWebSettings
        access?.bind { settings.blockNetworkLoads = true }
        workers.setServiceWorkerClient(
            WorkerFilter(access, page.filter.state, page.filter.space)
        )
        // Restore network access only under a new grant for an unlocked,
        // passwordless Space. Protected workers always stay offline.
        if (access != null) {
            settings.blockNetworkLoads = access.blocked
            check(settings.blockNetworkLoads == access.blocked)
        }
    }

    private fun create(context: Context): WebView {
        val view =
            object : ChromiumSurface(context, page.forms) {
                override fun onCreateInputConnection(outAttrs: EditorInfo) =
                    super.onCreateInputConnection(outAttrs).observeInput(page)

                override fun dispatchKeyEvent(event: KeyEvent): Boolean {
                    event.observeInput(page)
                    return super.dispatchKeyEvent(event)
                }
            }
        try {
            configureWorkers(attach(view, profile))
            page.comparison?.install(view)
            edits.install(view)
            styled = styles.install(view)
        } catch (e: Exception) {
            edits.close()
            view.destroy()
            throw e
        }
        view.settings.apply {
            allowFileAccess = false
            allowContentAccess = false
            javaScriptCanOpenWindowsAutomatically = false
            mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
            safeBrowsingEnabled = true
            mediaPlaybackRequiresUserGesture = true
            javaScriptEnabled = true
            domStorageEnabled = true
            useWideViewPort = true
            loadWithOverviewMode = true
            setSupportMultipleWindows(true)
            setSupportZoom(true)
            builtInZoomControls = true
            displayZoomControls = false
        }
        view.setOnLongClickListener {
            !closed && browser === view && page.links.fromWebView(view)
        }
        // Android exposes no response body here. Reissuing the URL could
        // replay a signed request or lose this profile’s authentication.
        view.setDownloadListener { _, _, _, _, _ ->
            if (!closed) {
                page.comparison?.refuse()
                page.downloads?.unavailable(page)
            }
        }
        if (WebViewFeature.isFeatureSupported(WebViewFeature.NAVIGATION_LISTENER)) {
            locations = ChromiumLocation(requests, nativeEvents = true)
            WebViewCompat.addNavigationListener(
                view,
                object : NavigationListener {
                    override fun onNavigationStarted(navigation: androidx.webkit.Navigation) {
                        if (!closed && !navigation.isSameDocument) {
                            page.comparison?.leave()
                            requests.start(
                                navigation,
                                navigation.url,
                                navigation.wasInitiatedByPage(),
                            )
                        }
                    }

                    override fun onNavigationRedirected(navigation: androidx.webkit.Navigation) {
                        if (!closed) requests.redirect(navigation, navigation.url)
                    }

                    override fun onNavigationCompleted(navigation: androidx.webkit.Navigation) {
                        if (closed) return
                        // A download or an empty reply leaves the page in place.
                        if (!navigation.isSameDocument && !navigation.didCommit())
                            page.comparison?.stay()
                        val get = requests.finish(navigation, navigation.url)
                        if (navigation.didCommit()) {
                            locations.completed(
                                navigation.url,
                                navigation.isSameDocument,
                                get,
                                navigation.didCommitErrorPage(),
                                page = navigation.page,
                                traversal =
                                    navigation.isHistory ||
                                        navigation.isReload ||
                                        navigation.isRestore,
                            )
                        }
                    }

                    override fun onPageDeleted(page: androidx.webkit.Page) {
                        if (!closed) locations.deleted(page)
                    }
                },
            )
            if (page.ordinaryWebView) enableHistoryCache(view)
        } else {
            locations = ChromiumLocation(requests, nativeEvents = false)
        }
        view.webViewClient = Navigation()
        view.webChromeClient = Chrome()
        return view
    }

    private fun history(view: WebView) {
        page.back = view.canGoBack()
        page.forward = view.canGoForward()
    }

    private fun commit(view: WebView, url: String?): Boolean {
        if (closed || url == null || view.url != url || webAddress(url) == null) return false
        val update = locations.visible(url, page.edited, page.failure != null) ?: return false
        if (update.restored && !page.loading) page.started()
        committed = url
        if (update.restored) filter.started(url) else filter.moved(url)
        page.committed(url, update.share, update.sameDocument)
        history(view)
        // WebView omits onPageFinished on a cache hit. Mark the edit after
        // committing, so a peer close can still recover the restored draft.
        if (update.restored) {
            if (update.edited) page.userInput()
            // Nor does it send the icon again. Show the one this Page received.
            update.icon?.let { page.receivedIcon(url, it) }
            page.named(url, view.title)
            page.finished(true)
        }
        return update.restored
    }

    /** An older WebView has no world of its own for this. It still hides what it can. */
    private fun hide(view: WebView, url: String?) {
        if (styled || url == null) return
        scope.launch {
            val script = withContext(io) { filter.styles(url) }
            if (script.isNotEmpty() && !closed && view.url == url)
                view.evaluateJavascript(script, null)
        }
    }

    private fun stopped(url: String) {
        if (closed) return
        page.filter.stopped = url
        page.finished(false)
    }

    private fun openStopped() {
        val url = page.filter.stopped ?: return
        filter.permit(url)
        page.filter.stopped = null
        load(url)
    }

    private inner class Navigation : WebViewClient() {
        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
            val url = request.url.toString()
            if (!request.isForMainFrame)
                return request.url.scheme !in listOf("https", "http", "about", "data", "blob")
            if (webAddress(url) == null || filter.stops(url, request.method)) return true
            page.access.invalidate()
            requests.request(url, request.method == "GET", request.isRedirect)
            return false
        }

        override fun shouldInterceptRequest(
            view: WebView,
            request: WebResourceRequest,
        ): WebResourceResponse? {
            if (request.isForMainFrame) {
                requests.request(
                    request.url.toString(),
                    request.method == "GET",
                    request.isRedirect,
                )
            }
            return filter.intercept(request)
        }

        override fun onPageStarted(view: WebView, url: String?, favicon: Bitmap?) {
            if (closed) return
            page.started()
            filter.started(url.orEmpty())
            locations.started(page.edited)
            committed = null
        }

        override fun onPageCommitVisible(view: WebView, url: String?) {
            if (!commit(view, url) && committed == url) hide(view, url)
        }

        override fun doUpdateVisitedHistory(view: WebView, url: String?, isReload: Boolean) {
            if (closed) return
            history(view)
            val previous = committed
            if (commit(view, url)) return
            if (
                !page.loading &&
                    page.failure == null &&
                    url != null &&
                    committed == url &&
                    previous != url
            ) {
                page.named(url, view.title)
                page.finished(true)
            }
        }

        override fun onPageFinished(view: WebView, url: String?) {
            if (closed || url == null) return
            val visible = view.url ?: return
            if (visible == url && commit(view, url)) return
            if (!locations.belongs(url, visible)) return
            if (page.failure == null && visible == committed) {
                page.named(visible, view.title)
            }
            page.finished(page.failure == null && visible == committed)
            history(view)
        }

        override fun onReceivedError(
            view: WebView,
            request: WebResourceRequest,
            error: WebResourceError,
        ) {
            if (!closed && request.isForMainFrame) {
                page.failure =
                    if (error.errorCode == ERROR_HOST_LOOKUP) "Couldn’t find this site."
                    else "This page couldn’t load."
                page.finished(false)
            }
        }

        override fun onReceivedSslError(view: WebView, handler: SslErrorHandler, error: SslError) {
            handler.cancel()
            if (!closed && error.url == view.url) {
                page.failure = "The site’s certificate is invalid."
                page.finished(false)
            }
        }

        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
            if (!closed) {
                page.failure = "Chromium stopped."
                page.finished(false)
            }
            close()
            return true
        }
    }

    private inner class Chrome : WebChromeClient() {
        override fun onShowCustomView(view: View, callback: CustomViewCallback) {
            if (closed) callback.onCustomViewHidden()
            else page.presentFullscreen(this@ChromiumPage, view, callback::onCustomViewHidden)
        }

        override fun onHideCustomView() {
            page.fullscreenEnded(this@ChromiumPage)
        }

        override fun onProgressChanged(view: WebView, newProgress: Int) {
            if (!closed) page.progress = newProgress
        }

        override fun onReceivedTitle(view: WebView, title: String?) {
            val where = committed ?: return
            if (!closed && view.url == where && page.failure == null) page.named(where, title)
        }

        override fun onReceivedIcon(view: WebView, icon: Bitmap?) {
            val address = committed ?: return
            if (closed || view.url != address || icon == null || page.icon != null) return
            // This callback names no page. A restored one shows only its own icon.
            if (!locations.takesIcon) return
            val raster = SitePixels.from(icon) ?: return
            page.receivedIcon(address, raster)
            if (page.icon != null) locations.rememberIcon(raster)
        }

        private fun ask(
            view: WebView,
            url: String?,
            message: String?,
            initial: String?,
            kind: QuestionKind,
            result: JsResult,
        ): Boolean {
            val offered =
                if (!closed && view === browser && url != null && view.url == committed) {
                    page.questions.offer(kind, url, message, initial) { answer ->
                        when {
                            answer == null -> result.cancel()
                            result is JsPromptResult -> result.confirm(answer)
                            else -> result.confirm()
                        }
                    }
                } else null
            if (offered == null) result.cancel()
            return true
        }

        override fun onJsAlert(view: WebView, url: String?, message: String?, result: JsResult) =
            ask(view, url, message, null, QuestionKind.Alert, result)

        override fun onJsConfirm(view: WebView, url: String?, message: String?, result: JsResult) =
            ask(view, url, message, null, QuestionKind.Confirm, result)

        override fun onJsPrompt(
            view: WebView,
            url: String?,
            message: String?,
            defaultValue: String?,
            result: JsPromptResult,
        ) = ask(view, url, message, defaultValue, QuestionKind.Prompt, result)

        override fun onJsBeforeUnload(
            view: WebView,
            url: String?,
            message: String?,
            result: JsResult,
        ): Boolean {
            result.confirm()
            return true
        }

        override fun onShowFileChooser(
            view: WebView,
            receive: ValueCallback<Array<Uri>>,
            parameters: FileChooserParams,
        ): Boolean {
            val mode = parameters.mode
            val read =
                Build.VERSION.SDK_INT < 37 ||
                    parameters.permissionMode == FileChooserParams.PERMISSION_MODE_READ
            val allowed =
                read &&
                    !parameters.isCaptureEnabled &&
                    (mode == FileChooserParams.MODE_OPEN ||
                        mode == FileChooserParams.MODE_OPEN_MULTIPLE)
            val requested =
                if (
                    allowed &&
                        !closed &&
                        view === browser &&
                        committed != null &&
                        view.url == committed
                ) {
                    page.uploads.offer(mode == FileChooserParams.MODE_OPEN_MULTIPLE) { copies ->
                        // These URIs never go into an Intent. Only the engine gets
                        // the private copies. File and content navigation stay off.
                        val live = !closed && view === browser && view.url == committed
                        receive.onReceiveValue(
                            copies?.takeIf { live }?.map(Uri::fromFile)?.toTypedArray()
                        )
                    }
                } else null
            if (requested == null) receive.onReceiveValue(null)
            return true
        }

        override fun onPermissionRequest(request: PermissionRequest) {
            page.comparison?.refuse()
            // WebView can introduce new resource kinds. Never pass through
            // the request array, even if a known resource is also present.
            val media = page.media
            val resources = request.resources?.toList().orEmpty()
            val camera = PermissionRequest.RESOURCE_VIDEO_CAPTURE
            val microphone = PermissionRequest.RESOURCE_AUDIO_CAPTURE
            val devices = DeviceInput.requested(camera in resources, microphone in resources)
            if (
                closed ||
                    browser == null ||
                    page.driver !== this@ChromiumPage ||
                    media == null ||
                    devices == null ||
                    resources.any { it != camera && it != microphone } ||
                    resources.size != resources.distinct().size
            ) {
                request.deny()
                return
            }
            val pending =
                media.offer(page, request.origin.toString(), devices, request) { approve ->
                    if (approve && !closed && page.driver === this@ChromiumPage) {
                        val reviewed = buildList {
                            if (devices.camera) add(camera)
                            if (devices.microphone) add(microphone)
                        }
                        request.grant(reviewed.toTypedArray())
                    } else request.deny()
                }
            if (!pending) request.deny()
        }

        override fun onPermissionRequestCanceled(request: PermissionRequest) {
            page.media?.withdrawn(request)
        }

        override fun onGeolocationPermissionsShowPrompt(
            origin: String,
            callback: GeolocationPermissions.Callback,
        ) {
            callback.invoke(origin, false, false)
        }

        override fun onCreateWindow(
            view: WebView,
            isDialog: Boolean,
            isUserGesture: Boolean,
            resultMsg: Message,
        ): Boolean {
            val opened =
                !closed &&
                    isUserGesture &&
                    view === browser &&
                    page.links.fromWebView(view, popup = true)
            if (!closed && !opened) page.comparison?.refuse()
            return false
        }
    }

    private fun connectForms(view: WebView) {
        page.access.attach(view) { address ->
            !closed &&
                view === browser &&
                view.url == committed &&
                committed?.let { webAddress(it)?.url } == address
        }
    }

    override fun attach(context: Context): View {
        check(!closed)
        browser?.let {
            window?.baseContext = context
            connectForms(it)
            return it
        }
        // Keep the live WebView through a configuration change without holding
        // the previous Activity as its base context while the tab is parked.
        val host = PageContext(context)
        val native = create(host)
        window = host
        browser = native
        application = context.applicationContext.also { it.registerComponentCallbacks(colors) }
        connectForms(native)
        muteOutput(!visible || page.muted)
        page.filter.renew = filter::prepare
        page.filter.openStopped = ::openStopped
        page.filter.moved = { scope.launch { filter.prepare() } }
        page.started()
        scope.launch {
            val permitted = filter.prepare()
            if (closed) return@launch
            if (permitted) firstLoad.allow()
            else {
                page.failure = BLOCKER_FAILED
                page.finished(false)
                close()
            }
        }
        return native
    }

    override fun present(visible: Boolean, focused: Boolean) {
        if (this.visible == visible || closed) return
        this.visible = visible
        if (visible) browser?.onResume() else browser?.onPause()
    }

    override fun release(view: View) {
        if (view !== browser) return
        page.access.detach(view)
        page.lifecycle(false, false)
        window?.baseContext = view.context.applicationContext
    }

    override fun go(url: String) {
        val dest = webAddress(url) ?: return
        firstLoad.go(dest.url)
    }

    private fun load(url: String) {
        val view = browser ?: return
        page.started()
        // Keep the current page and its address when the next one is stopped.
        if (filter.stops(url)) return
        requests.open(url)
        view.loadUrl(url)
    }

    override fun stop() {
        firstLoad.stop()
        browser?.stopLoading()
        page.loading = false
    }

    override fun reload() {
        page.access.invalidate()
        firstLoad.reload(page.url) { browser?.reload() }
    }

    override fun back() {
        page.access.invalidate()
        browser?.goBack()
    }

    override fun forward() {
        page.access.invalidate()
        browser?.goForward()
    }

    override fun find(text: String, backward: Boolean) {
        if (text.isEmpty()) browser?.clearMatches()
        else if (page.findText == text) browser?.findNext(!backward)
        else browser?.findAllAsync(text)
        page.findText = text
    }

    override fun close() {
        page.fullscreenEnded(this)
        page.comparison?.close()
        closed = true
        application?.unregisterComponentCallbacks(colors)
        application = null
        edits.close()
        if (styled) styles.close()
        work.cancel()
        page.filter.renew = null
        page.filter.openStopped = null
        page.filter.moved = {}
        page.links.reset()
        page.questions.cancel()
        page.uploads.close()
        val old = browser ?: return
        page.access.detach(old)
        browser = null
        (old.parent as? android.view.ViewGroup)?.removeView(old)
        old.destroy()
        page.media?.closed(page)
        window?.baseContext = old.context.applicationContext
        window = null
    }
}
