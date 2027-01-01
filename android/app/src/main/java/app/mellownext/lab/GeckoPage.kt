package app.mellownext.lab

import android.content.Context
import android.os.Build
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import app.mellownext.core.webAddress
import kotlinx.coroutines.*
import org.mozilla.geckoview.*

/**
 * A SurfaceView skips a copy and a frame of delay, but it is no part of the window's own image.
 * Hiding the window leaves it in view, so private and protected pages never get one. A comparison
 * reads the image of the window. A page that loads behind another has to stay invisible. Before
 * Android 13 only FLAG_SECURE keeps a page out of the recent apps. That was checked with this
 * surface on Android 15, and nothing older than Android 12 gets it.
 */
internal fun MobileTab.geckoBackend(faster: Boolean, sdk: Int = Build.VERSION.SDK_INT): Int =
    if (
        faster &&
            sdk >= Build.VERSION_CODES.S &&
            sites != null &&
            comparison == null &&
            partition == null &&
            privateContext == null &&
            !behind
    )
        GeckoView.BACKEND_SURFACE_VIEW
    else GeckoView.BACKEND_TEXTURE_VIEW

/** A session remains alive when its view leaves the composition. */
internal class GeckoPage(private val page: MobileTab, private val blocker: Blocker) : NativePage {
    private val privateContext = page.privateContext
    private val session =
        GeckoSession(
            GeckoSessionSettings.Builder()
                .contextId(privateContext ?: requireNotNull(page.sites).gecko)
                .usePrivateMode(privateContext != null)
                .suspendMediaWhenInactive(true)
                // Our own rules decide, so that the switch for a site covers everything.
                .useTrackingProtection(false)
                .build()
        )
    // Gecko accepts mute changes before playback activates. Register the
    // delegate before opening so its media control module is listening.
    private val sound = object : MediaSession(session) {}
    override val canMute = true

    override fun muteOutput(muted: Boolean) {
        if (!closed && session.isOpen) sound.muteAudio(muted)
    }

    private var screen: GeckoView? = null
    private var backend: Int? = null
    private var closed = false
    private var opened = false
    private var active = false
    private var focused = false
    private val navigation = GeckoLocation()
    private var guard: Blocker.Guard? = null
    private val scope = MainScope()
    private val firstLoad =
        FirstLoad(page.url) { url ->
            if (session.valid() && session.isOpen) {
                navigation.typed = url
                session.loadUri(url)
            }
        }
    private var success = false
    private var name: String? = null

    init {
        page.partition?.let { check(privateContext == it.context) }
        session.mediaSessionDelegate =
            object : MediaSession.Delegate {
                override fun onActivated(session: GeckoSession, mediaSession: MediaSession) {
                    if (session.valid()) mediaSession.muteAudio(!page.visible || page.muted)
                }
            }
        val policy = GeckoDevicePolicy(page) { it.valid() && page.driver === this }
        session.permissionDelegate = policy
        session.mediaDelegate = policy
        session.navigationDelegate = Navigation()
        session.contentDelegate = Content()
        session.progressDelegate = Progress()
    }

    private fun stopped() {
        if (closed) return
        page.failure = "Gecko stopped."
        page.finished(false)
        close()
    }

    private fun GeckoSession.valid() = this === session && !closed && page.alive

    private inner class Navigation : GeckoSession.NavigationDelegate {
        override fun onLoadRequest(
            session: GeckoSession,
            request: GeckoSession.NavigationDelegate.LoadRequest,
        ): GeckoResult<AllowOrDeny> {
            if (!session.valid() || webAddress(request.uri) == null)
                return GeckoResult.fromValue(AllowOrDeny.DENY)
            if (request.target == GeckoSession.NavigationDelegate.TARGET_WINDOW_NEW) {
                if (request.hasUserGesture) page.openLink(request.uri) else page.comparison?.refuse()
                return GeckoResult.fromValue(AllowOrDeny.DENY)
            }
            page.access.invalidate()
            page.comparison?.leave()
            val guard = guard ?: return GeckoResult.fromValue(AllowOrDeny.DENY)
            if (guard.ready) return GeckoResult.fromValue(AllowOrDeny.ALLOW)
            // The extension is starting again. Hold the address, not the app.
            val answer = GeckoResult<AllowOrDeny>()
            scope.launch {
                val permitted = guard.prepare()
                answer.complete(if (permitted) AllowOrDeny.ALLOW else AllowOrDeny.DENY)
                if (!permitted && session.valid()) unprotected()
            }
            return answer
        }

        override fun onLocationChange(
            session: GeckoSession,
            url: String?,
            perms: List<GeckoSession.PermissionDelegate.ContentPermission>,
            hasUserGesture: Boolean,
        ) {
            if (!session.valid() || url == null) return
            val next = webAddress(url)?.url ?: return
            val sameDocument = navigation.move(next)
            if (!sameDocument) page.filter.restarted()
            page.committed(next, navigation.share, sameDocument)
            if (!page.loading && navigation.share && page.failure == null) page.finished(true)
        }

        override fun onCanGoBack(session: GeckoSession, canGoBack: Boolean) {
            if (session.valid()) page.back = canGoBack
        }

        override fun onCanGoForward(session: GeckoSession, canGoForward: Boolean) {
            if (session.valid()) page.forward = canGoForward
        }

        override fun onLoadError(
            session: GeckoSession,
            url: String?,
            error: WebRequestError,
        ): GeckoResult<String>? {
            if (session.valid()) {
                navigation.typed = null
                page.failure =
                    when (error.code) {
                        WebRequestError.ERROR_UNKNOWN_HOST -> "Couldn’t find this site."
                        WebRequestError.ERROR_SECURITY_BAD_CERT,
                        WebRequestError.ERROR_BAD_HSTS_CERT -> "The site’s certificate is invalid."
                        WebRequestError.ERROR_CONNECTION_REFUSED ->
                            "This site refused the connection."
                        else -> "This page couldn’t load."
                    }
                page.finished(false)
            }
            return null
        }
    }

    private inner class Progress : GeckoSession.ProgressDelegate {
        override fun onPageStart(session: GeckoSession, url: String) {
            if (!session.valid()) return
            navigation.start()
            page.filter.stopped = null
            name = null
            success = false
            page.started()
        }

        override fun onProgressChange(session: GeckoSession, progress: Int) {
            if (session.valid()) page.progress = progress
        }

        override fun onPageStop(session: GeckoSession, success: Boolean) {
            if (!session.valid()) return
            this@GeckoPage.success = success && page.failure == null
            page.finished(this@GeckoPage.success)
        }
    }

    private inner class Content : GeckoSession.ContentDelegate {
        override fun onFullScreen(session: GeckoSession, fullScreen: Boolean) {
            if (!session.valid()) return
            if (fullScreen)
                page.presentFullscreen(this@GeckoPage, null) {
                    if (session.valid() && session.isOpen) session.exitFullScreen()
                }
            else page.fullscreenEnded(this@GeckoPage)
        }

        override fun onContextMenu(
            session: GeckoSession,
            screenX: Int,
            screenY: Int,
            element: GeckoSession.ContentDelegate.ContextElement,
        ) {
            if (session.valid()) page.links.offer(element.linkUri)
        }

        override fun onTitleChange(session: GeckoSession, title: String?) {
            if (!session.valid()) return
            name = title
            navigation.current?.let { page.named(it, title) }
        }

        override fun onExternalResponse(session: GeckoSession, response: WebResponse) {
            if (session.valid()) page.comparison?.refuse()
            val files = page.downloads
            if (session.valid() && files != null) files.offer(page, response)
            else runCatching { response.body?.close() }
        }

        override fun onCrash(session: GeckoSession) = stopped()

        override fun onKill(session: GeckoSession) = stopped()
    }

    private inner class Method : WebExtension.MessageDelegate {
        override fun onConnect(port: WebExtension.Port) {
            val channel = page.comparison
            val sender = port.sender
            if (
                channel == null ||
                    !session.valid() ||
                    privateContext != null ||
                    port.name != "mellow_navigation" ||
                    sender.session !== session ||
                    !sender.isTopLevel ||
                    sender.environmentType != WebExtension.MessageSender.ENV_TYPE_CONTENT_SCRIPT ||
                    webAddress(sender.url) == null
            ) {
                port.disconnect()
                return
            }
            port.setDelegate(
                object : WebExtension.PortDelegate {
                    override fun onPortMessage(message: Any, port: WebExtension.Port) {
                        if (message is String && session.valid()) channel.receive(port, message)
                    }

                    override fun onDisconnect(port: WebExtension.Port) = channel.disconnect(port)
                }
            )
            channel.connect(port) { json ->
                port.postMessage(org.json.JSONObject().put("json", json))
            }
        }

        override fun onMessage(
            nativeApp: String,
            message: Any,
            sender: WebExtension.MessageSender,
        ): GeckoResult<Any>? {
            if (
                !session.valid() ||
                    nativeApp != "mellow_navigation" ||
                    sender.session !== session ||
                    !sender.isTopLevel ||
                    sender.environmentType != WebExtension.MessageSender.ENV_TYPE_CONTENT_SCRIPT
            )
                return null
            val source = webAddress(sender.url)?.url ?: return null
            if (message == "linked-input")
                return GeckoResult.fromValue<Any>(page.comparison != null && privateContext == null)
            if (message is String && page.icon == null && navigation.acceptsIcon(source)) {
                readGeckoIcon(message)?.let { page.receivedIcon(source, it) }
            }
            when (message) {
                "edited" -> {
                    val repeat = GeckoResult<Any>()
                    if (!navigation.edited(source) { repeat.complete(it) }) return repeat
                    page.userInput()
                }
                "get" ->
                    if (page.failure == null)
                        navigation.verifiedGet(source)?.let { live ->
                            page.committed(live, true, proof = true)
                            page.named(live, name)
                            if (success) page.finished(true)
                        }
            }
            return null
        }
    }

    private fun open(addon: WebExtension?) {
        if (closed || !page.alive || session.isOpen) return
        if (privateContext == null && addon != null)
            session.webExtensionController.setMessageDelegate(addon, Method(), "mellow_navigation")
        // For isolated Spaces this path runs only after the private
        // extension check. Preview and engine comparisons have no owner.
        page.partition?.keepGecko { keepPrivateContext(blocker.runtime, it) }
        session.open(blocker.runtime)
        screen?.setSession(session)
        session.setActive(active)
        muteOutput(!page.visible || page.muted)
        guard =
            if (privateContext != null)
                blocker.guard(session, privateContext, page.filter, Reports())
            else
                blocker.guardShared(
                    session,
                    requireNotNull(page.sites).gecko,
                    page.filter,
                    Reports(),
                )
        page.filter.renew = { guard?.renew() == true }
        page.filter.openStopped = { guard?.openStopped() }
        page.filter.moved = { scope.launch { guard?.renew() } }
        scope.launch {
            val permitted = guard?.prepare() == true
            if (!session.valid()) return@launch
            if (permitted) firstLoad.allow() else unprotected()
        }
    }

    private fun unprotected() {
        page.failure = BLOCKER_FAILED
        page.finished(false)
        close()
    }

    private inner class Reports : FilterSink {
        override fun filtering(enabled: Boolean, blocked: Long, recent: List<FilterHit>) {
            if (session.valid()) page.filter.report(enabled, blocked, recent)
        }

        override fun stopped(url: String) {
            if (!session.valid()) return
            page.filter.stopped = url
            page.finished(false)
        }

        override fun allowed(url: String) {
            if (!session.valid() || !session.isOpen) return
            page.filter.stopped = null
            navigation.typed = null
            session.loadUri(url)
        }
    }

    override fun attach(context: Context): View {
        check(!closed)
        if (page.sites != null && session.promptDelegate == null) {
            session.promptDelegate =
                GeckoQuestions(page, GeckoHeadings(context), context.applicationContext) {
                    it.valid()
                }
        }
        val view =
            object : GeckoSurface(context, page.forms) {
                override fun onCreateInputConnection(outAttrs: EditorInfo) =
                    super.onCreateInputConnection(outAttrs).observeInput(page)

                override fun dispatchKeyEvent(event: KeyEvent): Boolean {
                    event.observeInput(page)
                    return super.dispatchKeyEvent(event)
                }
            }
        // GeckoView starts with a SurfaceView. Asking for that again gives it
        // a second one that never hears about its surface and stays black.
        val app = context.applicationContext as? LabApplication
        val backend = backend ?: page.geckoBackend(app?.profiles?.fasterGecko == true)
        this.backend = backend
        // Its cover is white, which flashes in a dark theme at each tab switch.
        if (backend == GeckoView.BACKEND_SURFACE_VIEW) view.coverUntilFirstPaint(page.cover)
        else view.setViewBackend(backend)
        screen?.let(page.access::detach)
        screen?.releaseSession()
        screen = view
        page.access.attach(view) { address ->
            !closed && screen === view && navigation.current == address && session.isOpen
        }
        if (!opened) {
            opened = true
            if (privateContext == null) blocker.navigation.accept({ open(it) }, { open(null) })
            else
                blocker.runtime.inspectPrivateExtensions { safe ->
                    if (!closed && page.alive) {
                        if (safe) runCatching { open(null) }.onFailure { stopped() }
                        else {
                            page.failure =
                                "Couldn’t confirm that extensions stay out of private GeckoView tabs."
                            page.finished(false)
                            close()
                        }
                    }
                }
        } else if (session.isOpen) view.setSession(session)
        return view
    }

    override fun release(view: View) {
        if (screen !== view) return
        screen?.let(page.access::detach)
        screen?.releaseSession()
        screen = null
        page.lifecycle(false, false)
    }

    override fun present(visible: Boolean, focused: Boolean) {
        if (closed) return
        if (active != visible && session.isOpen) session.setActive(visible)
        active = visible
        if (this.focused != focused && session.isOpen) {
            session.setFocused(focused)
        }
        this.focused = focused
    }

    override fun go(url: String) {
        val dest = webAddress(url) ?: return
        page.access.invalidate()
        firstLoad.go(dest.url)
    }

    override fun stop() {
        firstLoad.stop()
        navigation.typed = null
        if (session.isOpen) session.stop()
        page.loading = false
    }

    override fun reload() {
        page.access.invalidate()
        firstLoad.reload(page.url) { if (session.isOpen) session.reload() }
    }

    override fun back() {
        page.access.invalidate()
        if (session.isOpen) session.goBack()
    }

    override fun forward() {
        page.access.invalidate()
        if (session.isOpen) session.goForward()
    }

    override fun find(text: String, backward: Boolean) {
        if (!session.isOpen) return
        if (text.isBlank()) session.finder.clear()
        else {
            session.finder.displayFlags = GeckoSession.FINDER_DISPLAY_HIGHLIGHT_ALL
            session.finder.find(
                text,
                if (backward) GeckoSession.FINDER_FIND_BACKWARDS
                else GeckoSession.FINDER_FIND_FORWARD,
            )
        }
        page.findText = text
    }

    override fun close() {
        if (closed) return
        page.fullscreenEnded(this)
        page.comparison?.close()
        closed = true
        navigation.close()
        guard?.close()
        guard = null
        scope.cancel()
        page.filter.renew = null
        page.filter.openStopped = null
        page.filter.moved = {}
        firstLoad.stop()
        page.links.reset()
        page.questions.cancel()
        page.uploads.close()
        session.promptDelegate = null
        session.mediaSessionDelegate = null
        session.mediaDelegate = null
        session.permissionDelegate = WebMediaPolicy
        screen?.let(page.access::detach)
        screen?.releaseSession()
        screen = null
        if (session.isOpen) session.close()
        page.media?.closed(page)
        if (privateContext != null && page.partition == null)
            blocker.runtime.storageController.clearDataForSessionContext(privateContext)
    }
}

// Gecko clears private cookies on last-pb-context-exited. Keep one empty,
// inactive window alive through tab closure and engine switches. It never
// receives a page URL, a display, a delegate or a reference to an Activity.
private fun keepPrivateContext(runtime: GeckoRuntime, id: String): AutoCloseable {
    val blank =
        GeckoSession(
            GeckoSessionSettings.Builder()
                .contextId(id)
                .usePrivateMode(true)
                .suspendMediaWhenInactive(true)
                .build()
        )
    val owner = AutoCloseable {
        try {
            if (blank.isOpen) blank.close()
        } finally {
            runtime.storageController.clearDataForSessionContext(id)
        }
    }
    try {
        blank.open(runtime)
        blank.setActive(false)
        return owner
    } catch (failure: Exception) {
        owner.close()
        throw failure
    }
}
