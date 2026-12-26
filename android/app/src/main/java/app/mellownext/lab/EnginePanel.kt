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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.net.toUri
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import app.mellownext.core.Page
import app.mellownext.core.Session
import org.mozilla.geckoview.*

@Composable
internal fun EnginePanel(session: Session, requested: String?) {
    val context = LocalContext.current
    val blocker = remember { (context.applicationContext as LabApplication).blocker }
    var isolated by remember { mutableStateOf(false) }
    var chromiumFirst by remember { mutableStateOf(requested == "Chromium") }
    var generation by remember { mutableIntStateOf(0) }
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
            TextButton(onClick = { chromiumFirst = !chromiumFirst }) { Text("Swap") }
            TextButton(onClick = { generation++ }) { Text("Reload") }
            if (!isolated) BlockerButtons(blocker)
        }
        if (blocker.message.isNotEmpty())
            Text(blocker.message, modifier = Modifier.padding(horizontal = 12.dp))
        if (requested == "WebKit")
            Text(
                "WebKit requested · unavailable here",
                modifier = Modifier.padding(horizontal = 14.dp),
                fontSize = 13.sp,
            )
        key(isolated, generation, blocker.extension != null) {
            val left = remember { session.page(isolated) }
            val right = remember { session.page(isolated) }
            Row(Modifier.fillMaxSize()) {
                for (first in listOf(true, false)) {
                    val chromium = first == chromiumFirst
                    key(chromium, first) {
                        Column(Modifier.weight(1f).fillMaxHeight()) {
                            val label =
                                if (chromium)
                                    "WebView " +
                                        (WebView.getCurrentWebViewPackage()
                                            ?.versionName
                                            ?.substringBefore('.') ?: "")
                                else "GeckoView 162"
                            Text(
                                label,
                                color = Pine,
                                fontSize = 13.sp,
                                modifier =
                                    Modifier.fillMaxWidth()
                                        .background(
                                            if (chromium) Mint
                                            else androidx.compose.ui.graphics.Color(0xfff8e6bf)
                                        )
                                        .padding(8.dp),
                            )
                            var failed by remember { mutableStateOf(false) }
                            when {
                                failed ->
                                    Text(
                                        "Renderer stopped. Reload to try again.",
                                        modifier = Modifier.padding(12.dp),
                                    )
                                chromium -> ChromiumPane(right, isolated) { failed = true }
                                !blocker.inspected ->
                                    Text("Checking extensions…", modifier = Modifier.padding(12.dp))
                                isolated && blocker.extension != null ->
                                    Text(
                                        "Remove uBlock Origin from the ordinary Space before testing isolated Gecko pages.",
                                        modifier = Modifier.padding(12.dp),
                                    )
                                else -> GeckoPane(blocker, left, isolated) { failed = true }
                            }
                        }
                    }
                    if (first) VerticalDivider()
                }
            }
        }
    }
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
            WebView(context).apply {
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
                            val target = request.url
                            if (
                                target.scheme != origin.scheme ||
                                    target.authority != origin.authority ||
                                    target.path?.startsWith("/ads/") == true
                            ) {
                                return WebResourceResponse(
                                    "text/plain",
                                    "UTF-8",
                                    403,
                                    "Blocked",
                                    emptyMap(),
                                    "".byteInputStream(),
                                )
                            }
                            return null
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
private fun GeckoPane(blocker: Blocker, page: Page, isolated: Boolean, failed: () -> Unit) {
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
            GeckoView(context).apply {
                setViewBackend(GeckoView.BACKEND_TEXTURE_VIEW)
                setSession(native)
                native.loadUri(page.url)
            }
        },
        onRelease = { view ->
            view.releaseSession()?.let { native ->
                blocker.detach(native)
                if (native.isOpen) native.close()
            }
        },
    )
}
