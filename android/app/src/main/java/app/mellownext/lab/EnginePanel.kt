package app.mellownext.lab

import android.annotation.SuppressLint
import android.webkit.*
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.net.toUri
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import app.mellownext.core.Action
import app.mellownext.core.Page
import app.mellownext.core.Row as TabRow
import app.mellownext.core.Session
import org.mozilla.geckoview.*

private val comparison = listOf(LoadedPane("gecko", false), LoadedPane("chromium", true))

@Composable
internal fun EnginePanel(
    session: Session,
    loaded: List<LoadedPane>,
    rows: List<TabRow>,
    pages: MutableMap<String, String>,
    perform: (Action, String, String) -> Unit,
) {
    val context = LocalContext.current
    val blocker = remember { (context.applicationContext as LabApplication).blocker }
    var isolated by remember { mutableStateOf(false) }
    var reversed by remember { mutableStateOf(false) }
    var generation by remember { mutableIntStateOf(0) }
    val panes = loaded.ifEmpty { if (reversed) comparison.reversed() else comparison }
    var selected by remember { mutableStateOf(panes.first().id) }
    val current = panes.firstOrNull { it.id == selected } ?: panes.first()
    val split = loaded.isSharedSplit(rows)
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val narrow = maxWidth < 600.dp && panes.size > 1
        Column(Modifier.fillMaxSize()) {
            Row(
                Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                FilterChip(
                    selected = isolated,
                    enabled = !blocker.busy,
                    onClick = { isolated = !isolated },
                    label = { Text(if (isolated) "Isolated" else "Ordinary") },
                )
                if (split || loaded.isEmpty())
                    TextButton(
                        onClick = {
                            if (split) perform(Action.SWAP, current.id, "")
                            else reversed = !reversed
                        }
                    ) {
                        Text("Swap panes")
                    }
                TextButton(onClick = { generation++ }) { Text("Reload") }
                if (!isolated && panes.any { !it.chromium }) BlockerButtons(blocker)
            }
            if (blocker.message.isNotEmpty())
                Text(blocker.message, modifier = Modifier.padding(horizontal = 12.dp))
            if (narrow)
                Row(
                    Modifier.fillMaxWidth().padding(horizontal = 10.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    for (pane in panes) {
                        val name =
                            if (pane.localCopy) "Local copy"
                            else
                                rows.firstOrNull { it.id == pane.id }?.title
                                    ?: if (pane.chromium) "WebView" else "GeckoView"
                        FilterChip(
                            modifier = Modifier.weight(1f),
                            selected = current == pane,
                            onClick = { selected = pane.id },
                            label = { Text(name, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                        )
                    }
                }
            // Keep the keyed AndroidViews in the same composition when folding,
            // focusing the other pane or receiving a shared layout edit.
            Row(Modifier.fillMaxSize()) {
                for ((index, pane) in panes.withIndex()) {
                    val visible = !narrow || current == pane
                    if (!narrow && index > 0) VerticalDivider()
                    key(
                        pane.id,
                        pane.chromium,
                        isolated,
                        generation,
                        !pane.chromium && blocker.extension != null,
                    ) {
                        val tab =
                            if (pane.localCopy) null else rows.firstOrNull { it.id == pane.id }
                        val size =
                            if (visible) Modifier.weight(1f)
                            else Modifier.width(0.dp).clipToBounds().clearAndSetSemantics {}
                        Column(
                            size.fillMaxHeight().pointerInput(pane.id) {
                                awaitPointerEventScope {
                                    while (true) {
                                        val event = awaitPointerEvent(PointerEventPass.Initial)
                                        if (event.type == PointerEventType.Press) selected = pane.id
                                    }
                                }
                            }
                        ) {
                            val page = remember { session.page(isolated) }
                            DisposableEffect(page.id) {
                                pages[pane.id] = page.id
                                onDispose { pages.remove(pane.id, page.id) }
                            }
                            val label =
                                if (pane.chromium)
                                    "WebView " +
                                        (WebView.getCurrentWebViewPackage()
                                            ?.versionName
                                            ?.substringBefore('.') ?: "")
                                else "GeckoView 162"
                            val actual = if (pane.chromium) "Chromium" else "Gecko"
                            Row(
                                Modifier.fillMaxWidth()
                                    .background(
                                        if (pane.chromium) Mint
                                        else androidx.compose.ui.graphics.Color(0xfff8e6bf)
                                    )
                                    .padding(horizontal = 8.dp, vertical = 5.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Column(Modifier.weight(1f)) {
                                    if (pane.localCopy)
                                        Text(
                                            "Local copy · Copy your text before leaving.",
                                            fontSize = 12.sp,
                                        )
                                    if (tab != null)
                                        Text(
                                            tab.title,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    Text(label, color = Pine, fontSize = 13.sp)
                                    if (
                                        tab != null &&
                                            tab.requested != "Inherit" &&
                                            tab.requested != actual
                                    ) {
                                        Text("${tab.requested} requested", fontSize = 12.sp)
                                    }
                                }
                                if (tab != null) {
                                    var confirm by remember { mutableStateOf(false) }
                                    fun switch() =
                                        perform(
                                            Action.TAB_ENGINE,
                                            tab.id,
                                            if (pane.chromium) "Gecko" else "Chromium",
                                        )
                                    TextButton(
                                        enabled =
                                            !blocker.busy &&
                                                (!isolated ||
                                                    blocker.extension == null ||
                                                    !pane.chromium),
                                        onClick = {
                                            if ((session.evidence(page.id)?.keystrokes ?: 0u) > 0u)
                                                confirm = true
                                            else switch()
                                        },
                                    ) {
                                        Text("Switch")
                                    }
                                    if (confirm)
                                        AlertDialog(
                                            onDismissRequest = { confirm = false },
                                            title = { Text("Switch engines?") },
                                            text = {
                                                Text(
                                                    "Switching will discard the text in this test page."
                                                )
                                            },
                                            confirmButton = {
                                                TextButton(
                                                    onClick = {
                                                        confirm = false
                                                        switch()
                                                    }
                                                ) {
                                                    Text("Switch")
                                                }
                                            },
                                            dismissButton = {
                                                TextButton(onClick = { confirm = false }) {
                                                    Text("Cancel")
                                                }
                                            },
                                        )
                                }
                            }
                            var failed by remember { mutableStateOf(false) }
                            when {
                                failed ->
                                    Text(
                                        "Renderer stopped. Reload to try again.",
                                        modifier = Modifier.padding(12.dp),
                                    )
                                pane.chromium -> ChromiumPane(page, isolated) { failed = true }
                                !blocker.inspected ->
                                    Text("Checking extensions…", modifier = Modifier.padding(12.dp))
                                isolated &&
                                    (blocker.inspectionFailed || blocker.extension != null) ->
                                    Text(
                                        "Remove uBlock Origin from the ordinary Space before testing isolated Gecko pages.",
                                        modifier = Modifier.padding(12.dp),
                                    )
                                else ->
                                    GeckoPane(blocker, page, isolated, current == pane) {
                                        failed = true
                                    }
                            }
                        }
                    }
                }
            }
        }
    }
}

private fun ProbeResources.intercept(request: WebResourceRequest): WebResourceResponse {
    val result = if (request.method == "GET") get(request.url.toString()) else ProbeResponse(403)
    val reason =
        when (result.status) {
            403 -> "Blocked"
            404 -> "Not Found"
            502 -> "Unavailable"
            else -> "OK"
        }
    return WebResourceResponse(
        result.type,
        "UTF-8",
        result.status,
        reason,
        result.headers,
        result.content.inputStream(),
    )
}

@SuppressLint("SetJavaScriptEnabled")
@Composable
private fun ChromiumPane(page: Page, isolated: Boolean, failed: () -> Unit) {
    val profiles = remember { WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE) }
    if (isolated && !profiles) {
        Text("This WebView cannot isolate profiles.", modifier = Modifier.padding(12.dp))
        return
    }
    AndroidView(
        modifier = Modifier.fillMaxSize(),
        factory = { context ->
            ChromiumSurface(context).apply {
                if (WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE))
                    WebViewCompat.setProfile(
                        this,
                        if (isolated) "ProbeIsolated" else "ProbeOrdinary",
                    )
                settings.javaScriptEnabled = true
                settings.domStorageEnabled = true
                settings.mediaPlaybackRequiresUserGesture = false
                settings.allowFileAccess = false
                settings.allowContentAccess = false
                val origin = page.url.toUri()
                val resources = ProbeResources(page.url)
                val workers =
                    if (WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE))
                        WebViewCompat.getProfile(this).serviceWorkerController
                    else ServiceWorkerController.getInstance()
                workers.serviceWorkerWebSettings.allowFileAccess = false
                workers.serviceWorkerWebSettings.allowContentAccess = false
                workers.setServiceWorkerClient(
                    object : ServiceWorkerClient() {
                        override fun shouldInterceptRequest(request: WebResourceRequest) =
                            resources.intercept(request)
                    }
                )
                webViewClient =
                    object : WebViewClient() {
                        override fun shouldOverrideUrlLoading(
                            view: WebView,
                            request: WebResourceRequest,
                        ) = request.url != origin

                        override fun shouldInterceptRequest(
                            view: WebView,
                            request: WebResourceRequest,
                        ): WebResourceResponse? {
                            if (
                                request.isForMainFrame &&
                                    request.url == origin &&
                                    request.method == "GET"
                            )
                                return null
                            return resources.intercept(request)
                        }

                        override fun onPageFinished(view: WebView, url: String?) {
                            view.evaluateJavascript(
                                "document.querySelector('.ad-banner')?.style.setProperty('display','none','important')",
                                null,
                            )
                        }

                        override fun onRenderProcessGone(
                            view: WebView,
                            detail: RenderProcessGoneDetail,
                        ): Boolean {
                            failed()
                            return true
                        }
                    }
                loadUrl(page.url)
            }
        },
        onRelease = { it.destroy() },
    )
}

@Composable
private fun GeckoPane(
    blocker: Blocker,
    page: Page,
    isolated: Boolean,
    focused: Boolean,
    failed: () -> Unit,
) {
    AndroidView(
        modifier = Modifier.fillMaxSize(),
        factory = { context ->
            val settings =
                GeckoSessionSettings.Builder()
                    .contextId(if (isolated) "probe-isolated" else "probe-ordinary")
                    .suspendMediaWhenInactive(true)
                    .useTrackingProtection(blocker.extension == null)
                    .build()
            val native = GeckoSession(settings)
            native.permissionDelegate = WebMediaPolicy
            native.navigationDelegate =
                object : GeckoSession.NavigationDelegate {
                    override fun onLoadRequest(
                        session: GeckoSession,
                        request: GeckoSession.NavigationDelegate.LoadRequest,
                    ): GeckoResult<AllowOrDeny> {
                        return GeckoResult.fromValue(
                            if (request.uri == page.url) AllowOrDeny.ALLOW else AllowOrDeny.DENY
                        )
                    }
                }
            native.contentDelegate =
                object : GeckoSession.ContentDelegate {
                    override fun onCrash(session: GeckoSession) {
                        failed()
                    }
                }
            native.open(blocker.runtime)
            if (!isolated) blocker.attach(native)
            GeckoSurface(context).apply {
                setViewBackend(GeckoView.BACKEND_TEXTURE_VIEW)
                setSession(native)
                native.loadUri(page.url)
            }
        },
        update = { view ->
            if (focused && !isolated) view.session?.let(blocker::activate)
        },
        onRelease = { view ->
            view.releaseSession()?.let { native ->
                blocker.detach(native)
                if (native.isOpen) native.close()
            }
        },
    )
}
