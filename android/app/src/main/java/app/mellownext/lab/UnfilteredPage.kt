package app.mellownext.lab

import android.content.Context
import android.view.View
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import app.mellownext.core.webAddress
import java.util.UUID
import kotlinx.coroutines.*
import org.mozilla.geckoview.*

/**
 * One page without any rules, for when they can't load. It runs in a private session of its own, so
 * it never sees the sign-ins or data of a Space. GeckoView does this for tabs of either engine,
 * because a WebView profile stays on disk. The next main navigation ends it.
 */
internal class UnfilteredPage(val url: String) : AutoCloseable {
    private val context = "unfiltered-" + UUID.randomUUID()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var session: GeckoSession? = null
    private var blocker: Blocker? = null
    private var pass: AutoCloseable? = null
    private var surface: GeckoView? = null
    private var requested = false
    private var committed = false

    var progress by mutableIntStateOf(0)
        private set

    var ended by mutableStateOf(false)
        private set

    private fun end() {
        ended = true
        close()
    }

    fun createSurface(host: Context): View {
        val view = GeckoSurface(host).also { it.setViewBackend(GeckoView.BACKEND_TEXTURE_VIEW) }
        try {
            start(view, (host.applicationContext as LabApplication).blocker)
        } catch (_: Exception) {
            end()
        } catch (_: LinkageError) {
            end()
        }
        return view
    }

    private fun start(view: GeckoView, blocker: Blocker) {
        check(session == null && !ended)
        this.blocker = blocker
        surface = view
        blocker.runtime.inspectPrivateExtensions { safe ->
            if (ended) return@inspectPrivateExtensions
            if (!safe) {
                end()
                return@inspectPrivateExtensions
            }
            val next =
                GeckoSession(
                    GeckoSessionSettings.Builder()
                        .usePrivateMode(true)
                        .contextId(context)
                        .useTrackingProtection(false)
                        .suspendMediaWhenInactive(true)
                        .build()
                )
            session = next
            next.permissionDelegate = WebMediaPolicy
            next.navigationDelegate = Navigation()
            next.contentDelegate = Content()
            next.progressDelegate = Progress()
            next.open(blocker.runtime)
            view.setSession(next)
            next.setActive(true)
            scope.launch {
                val pass = blocker.unfiltered(next, url, ::end)
                if (pass == null || ended) {
                    pass?.close()
                    end()
                    return@launch
                }
                this@UnfilteredPage.pass = pass
                requested = true
                next.loadUri(url)
            }
        }
    }

    private inner class Navigation : GeckoSession.NavigationDelegate {
        override fun onLoadRequest(
            session: GeckoSession,
            request: GeckoSession.NavigationDelegate.LoadRequest,
        ): GeckoResult<AllowOrDeny> {
            if (request.target == GeckoSession.NavigationDelegate.TARGET_WINDOW_NEW)
                return GeckoResult.fromValue(AllowOrDeny.DENY)
            val first =
                requested && !committed && webAddress(request.uri)?.url == webAddress(url)?.url
            if (first) return GeckoResult.fromValue(AllowOrDeny.ALLOW)
            // Leaving the page ends it. Gecko still waits for this answer, so close it after.
            if (requested) scope.launch(Dispatchers.Main) { end() }
            return GeckoResult.fromValue(AllowOrDeny.DENY)
        }

        override fun onLocationChange(
            session: GeckoSession,
            url: String?,
            perms: List<GeckoSession.PermissionDelegate.ContentPermission>,
            hasUserGesture: Boolean,
        ) {
            if (requested && webAddress(url.orEmpty()) != null) committed = true
        }

        override fun onLoadError(
            session: GeckoSession,
            url: String?,
            error: WebRequestError,
        ): GeckoResult<String>? {
            end()
            return null
        }
    }

    private inner class Content : GeckoSession.ContentDelegate {
        override fun onCrash(session: GeckoSession) = end()

        override fun onKill(session: GeckoSession) = end()

        override fun onExternalResponse(session: GeckoSession, response: WebResponse) {
            runCatching { response.body?.close() }
        }

        override fun onFullScreen(session: GeckoSession, fullScreen: Boolean) {
            if (fullScreen) session.exitFullScreen()
        }
    }

    private inner class Progress : GeckoSession.ProgressDelegate {
        override fun onProgressChange(session: GeckoSession, progress: Int) {
            this@UnfilteredPage.progress = progress
        }
    }

    override fun close() {
        ended = true
        scope.cancel()
        surface?.releaseSession()
        surface = null
        val old = session
        session = null
        if (old?.isOpen == true) old.close()
        pass?.close()
        pass = null
        blocker?.runtime?.storageController?.clearDataForSessionContext(context)
        blocker = null
    }
}

@Composable
internal fun UnfilteredView(page: UnfilteredPage, leave: () -> Unit) {
    val p = LocalShades.current
    DisposableEffect(page) { onDispose { page.close() } }
    Column(Modifier.fillMaxSize().background(p.panel)) {
        Row(
            Modifier.fillMaxWidth().padding(start = 14.dp, end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Glyph(R.drawable.ic_shield_off, size = 18.dp, color = p.error)
            Text(
                "No blocking · Not signed in · Nothing is kept",
                Modifier.weight(1f).semantics { liveRegion = LiveRegionMode.Polite },
                color = p.ink,
                fontSize = 13.sp,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            TextButton(onClick = leave) { Text("Close") }
        }
        if (page.ended)
            Box(Modifier.fillMaxSize().padding(22.dp), contentAlignment = Alignment.Center) {
                Text(
                    "This page is closed. Without blocking, only one page can open, and links don’t work.",
                    color = p.sub,
                    textAlign = TextAlign.Center,
                )
            }
        else {
            if (page.progress in 1..99)
                LinearProgressIndicator(
                    progress = { page.progress / 100f },
                    modifier = Modifier.fillMaxWidth().height(2.dp),
                )
            AndroidView(page::createSurface, Modifier.fillMaxSize())
        }
    }
}
