package app.mellownext.lab

import android.content.Context
import androidx.compose.runtime.*
import app.mellownext.core.Address
import app.mellownext.core.siteOrigin
import app.mellownext.core.webAddress
import java.util.UUID
import kotlinx.coroutines.*
import org.mozilla.geckoview.*

// Private GeckoView sessions have no navigation extension to attest the
// HTTP method. Only the original external GET is eligible for transfer.
internal class PreviewNavigation(private val link: Address) {
    var location by mutableStateOf<Address?>(null)
        private set

    private var loaded by mutableStateOf(false)
    val offer: Address?
        get() = link.takeIf { loaded && location != null }

    var fullScreenOrigin by mutableStateOf<String?>(null)
        private set

    private var leave: (() -> Unit)? = null

    fun presentation(enter: Boolean, visible: Boolean, exit: () -> Unit) {
        if (!enter) {
            leave = null
            fullScreenOrigin = null
            return
        }
        val origin = location?.url?.let(::siteOrigin)
        if (!visible || !loaded || origin == null) {
            exit()
            return
        }
        fullScreenOrigin = origin
        leave = exit
    }

    fun exitFullScreen(): Boolean {
        val exit = leave ?: return false
        leave = null
        fullScreenOrigin = null
        exit()
        return true
    }

    fun begin() {
        exitFullScreen()
        loaded = false
        location = null
    }

    fun arrive(url: String?) {
        location = url?.let(::webAddress)
        if (fullScreenOrigin != null && location?.url?.let(::siteOrigin) != fullScreenOrigin)
            exitFullScreen()
    }

    fun finish(success: Boolean) {
        loaded = success
    }
}

/**
 * Isolated from BrowserState and its history, cookies, navigation messages and tab callbacks. A
 * second incoming link always gets a new context, including when both links have the same URL.
 */
internal class PreviewPage(val start: Address) : AutoCloseable {
    private val contextId = "preview-" + UUID.randomUUID()
    private var browser: GeckoSession? = null
    private var runtime: GeckoRuntime? = null
    private var surface: GeckoView? = null
    private var closed = false
    private var visible = false
    private val scope = MainScope()
    private var guard: Blocker.Guard? = null
    var stopped by mutableStateOf<String?>(null)
        private set

    private val navigation = PreviewNavigation(start)
    val location
        get() = navigation.location

    val offer
        get() = navigation.offer

    val fullScreenOrigin
        get() = navigation.fullScreenOrigin

    var failed by mutableStateOf(false)
        private set

    var back by mutableStateOf(false)
        private set

    var progress by mutableIntStateOf(0)
        private set

    private fun fail() {
        if (closed) return
        failed = true
        close()
    }

    private inner class Navigation : GeckoSession.NavigationDelegate {
        override fun onLoadRequest(
            session: GeckoSession,
            request: GeckoSession.NavigationDelegate.LoadRequest,
        ): GeckoResult<AllowOrDeny> {
            if (
                closed ||
                    webAddress(request.uri) == null ||
                    request.target == GeckoSession.NavigationDelegate.TARGET_WINDOW_NEW
            )
                return GeckoResult.fromValue(AllowOrDeny.DENY)
            val guard = guard ?: return GeckoResult.fromValue(AllowOrDeny.DENY)
            if (guard.ready) return GeckoResult.fromValue(AllowOrDeny.ALLOW)
            val answer = GeckoResult<AllowOrDeny>()
            scope.launch {
                answer.complete(if (guard.prepare()) AllowOrDeny.ALLOW else AllowOrDeny.DENY)
            }
            return answer
        }

        override fun onCanGoBack(session: GeckoSession, canGoBack: Boolean) {
            if (!closed) back = canGoBack
        }

        override fun onLocationChange(
            session: GeckoSession,
            url: String?,
            perms: List<GeckoSession.PermissionDelegate.ContentPermission>,
            hasUserGesture: Boolean,
        ) {
            if (!closed) navigation.arrive(url)
        }

        override fun onLoadError(
            session: GeckoSession,
            url: String?,
            error: WebRequestError,
        ): GeckoResult<String>? {
            if (stopped == null) fail()
            return null
        }
    }

    private inner class Reports : FilterSink {
        override fun filtering(enabled: Boolean, blocked: Long, recent: List<FilterHit>) = Unit

        override fun stopped(url: String) {
            if (!closed) stopped = url
        }

        override fun allowed(url: String) = Unit
    }

    private inner class Content : GeckoSession.ContentDelegate {
        override fun onCrash(session: GeckoSession) = fail()

        override fun onKill(session: GeckoSession) = fail()

        override fun onFullScreen(session: GeckoSession, fullScreen: Boolean) {
            if (closed || browser !== session) return
            navigation.presentation(fullScreen, visible) {
                if (session.isOpen) session.exitFullScreen()
            }
        }

        override fun onExternalResponse(session: GeckoSession, response: WebResponse) {
            runCatching { response.body?.close() }
        }
    }

    private inner class Progress : GeckoSession.ProgressDelegate {
        override fun onPageStart(session: GeckoSession, url: String) {
            if (closed) return
            progress = 0
            navigation.begin()
        }

        override fun onProgressChange(session: GeckoSession, progress: Int) {
            if (!closed) this@PreviewPage.progress = progress
        }

        override fun onPageStop(session: GeckoSession, success: Boolean) {
            if (closed) return
            progress = 100
            navigation.finish(success)
        }
    }

    fun createSurface(context: Context): android.view.View =
        try {
            val app = context.applicationContext as LabApplication
            attach(context, app.blocker, app.looseFilter())
        } catch (_: Exception) {
            fail()
            android.view.View(context)
        } catch (_: LinkageError) {
            fail()
            android.view.View(context)
        }

    private fun attach(context: Context, blocker: Blocker, filter: PageFilter): GeckoView {
        val engine = blocker.runtime
        check(!closed && browser == null)
        val view = GeckoSurface(context).also { it.setViewBackend(GeckoView.BACKEND_TEXTURE_VIEW) }
        surface = view
        runtime = engine
        engine.inspectPrivateExtensions { safe ->
            if (!closed) {
                if (!safe) fail()
                else
                    runCatching {
                        val session =
                            GeckoSession(
                                GeckoSessionSettings.Builder()
                                    .usePrivateMode(true)
                                    .contextId(contextId)
                                    .useTrackingProtection(false)
                                    .suspendMediaWhenInactive(true)
                                    .build()
                            )
                        browser = session
                        session.permissionDelegate = WebMediaPolicy
                        session.navigationDelegate = Navigation()
                        session.contentDelegate = Content()
                        session.progressDelegate = Progress()
                        session.open(engine)
                        view.setSession(session)
                        session.setActive(visible)
                        val next = blocker.guard(session, contextId, filter, Reports())
                        guard = next
                        scope.launch {
                            val permitted = next.prepare()
                            if (closed) return@launch
                            if (permitted) session.loadUri(start.url) else fail()
                        }
                    }
                        .onFailure { fail() }
            }
        }
        return view
    }

    fun activate(active: Boolean) {
        visible = active
        if (!active) navigation.exitFullScreen()
        browser?.takeIf { it.isOpen }?.setActive(active)
    }

    fun leaveVideo() {
        navigation.exitFullScreen()
    }

    fun previous(): Boolean {
        if (navigation.exitFullScreen()) return true
        if (closed || !back) return false
        browser?.goBack()
        return true
    }

    override fun close() {
        if (closed) return
        closed = true
        navigation.begin()
        guard?.close()
        guard = null
        scope.cancel()
        surface?.releaseSession()
        surface = null
        browser?.takeIf { it.isOpen }?.close()
        browser = null
        runtime?.storageController?.clearDataForSessionContext(contextId)
        runtime = null
    }
}

/** Both kinds of disposable Gecko session exclude private third-party extensions. */
internal fun GeckoRuntime.inspectPrivateExtensions(ready: (Boolean) -> Unit) {
    webExtensionController
        .list()
        .accept(
            { extensions ->
                ready(
                    extensions != null &&
                        extensions.none {
                            !it.isBuiltIn &&
                                it.metaData.enabled &&
                                it.metaData.allowedInPrivateBrowsing
                        }
                )
            },
            { ready(false) },
        )
}
