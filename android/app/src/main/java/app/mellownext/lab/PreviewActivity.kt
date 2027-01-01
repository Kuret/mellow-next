package app.mellownext.lab

import android.content.Intent
import android.content.res.Configuration
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import app.mellownext.core.Address
import app.mellownext.core.webAddress

internal fun incoming(intent: Intent): Address? {
    if (intent.action != Intent.ACTION_VIEW) return null
    return intent.dataString?.let(::webAddress)
}

/** The only exported link handler. App extras and referrer data never become browser commands. */
class PreviewActivity : ComponentActivity() {
    private val app
        get() = application as LabApplication

    private var current by mutableStateOf<PreviewPage?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        enableEdgeToEdge()
        // A reclaimed Preview can receive a new intent just before resume.
        // Never reopen the previous link from saved state.
        val link = if (savedInstanceState == null) incoming(intent) else null
        setIntent(Intent())
        if (savedInstanceState == null && link == null) {
            finish()
            return
        }
        if (link != null) current = PreviewPage(link)
        setBrowserContent {
            MellowTheme("System") {
                val page = current ?: return@MellowTheme
                if (app.formerBlocker.pending) {
                    FormerBlockerNote(::dismiss, app.formerBlocker::accept)
                    return@MellowTheme
                }
                key(page) {
                    if (page.fullScreenOrigin != null) ImmersiveVideo(window)
                    BackHandler { if (!page.previous()) dismiss() }
                    PreviewFrame(page, ::dismiss) { address ->
                        if (page === current && page.offer == address) {
                            app.offered.offer(address)
                            dismiss()
                            startActivity(Intent(this@PreviewActivity, BrowserActivity::class.java))
                        }
                    }
                }
            }
        }
    }

    // The link opens only once. Recreating this activity would close the page.
    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        enableEdgeToEdge()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        val link = incoming(intent) ?: return
        setIntent(Intent())
        current?.close()
        current = PreviewPage(link)
    }

    override fun onResume() {
        super.onResume()
        current?.activate(true) ?: finish()
    }

    override fun onPause() {
        current?.activate(false)
        super.onPause()
    }

    private fun dismiss() {
        current?.close()
        current = null
        finish()
    }

    override fun onDestroy() {
        current?.close()
        current = null
        super.onDestroy()
    }
}

@Composable
private fun PreviewFrame(page: PreviewPage, dismiss: () -> Unit, keep: (Address) -> Unit) {
    val p = LocalShades.current
    val current = page.location
    val offer = page.offer
    val address = current ?: page.start
    val origin = page.fullScreenOrigin
    val insets = if (origin == null) Modifier.safeDrawingPadding().imePadding() else Modifier
    Box(Modifier.fillMaxSize().background(p.wash)) {
        Column(Modifier.fillMaxSize().then(insets)) {
            if (origin == null)
                Row(
                    Modifier.fillMaxWidth().padding(end = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Tool(R.drawable.ic_x, "Dismiss Preview", click = dismiss)
                    if (page.back) Tool(R.drawable.ic_arrow_left, "Back") { page.previous() }
                    Column(Modifier.weight(1f).padding(vertical = 6.dp)) {
                        Text(
                            if (address.url.startsWith("http://")) "Preview · HTTP" else "Preview",
                            fontSize = 12.sp,
                            color = p.sub,
                        )
                        Text(
                            address.host,
                            color = p.ink,
                            maxLines = 1,
                            overflow = TextOverflow.StartEllipsis,
                        )
                    }
                    TextButton(onClick = { offer?.let(keep) }, enabled = offer != null) {
                        Text(
                            if (current != null && current != page.start) "Keep original link"
                            else "Keep"
                        )
                    }
                }
            if (origin == null && !page.failed && page.progress in 1..99)
                LinearProgressIndicator(
                    progress = { page.progress / 100f },
                    modifier = Modifier.fillMaxWidth().height(2.dp),
                )
            if (page.failed || page.stopped != null) {
                Box(Modifier.fillMaxSize().padding(24.dp), contentAlignment = Alignment.Center) {
                    Text(
                        if (page.stopped != null) STOPPED_TITLE else "Couldn’t open this Preview.",
                        color = p.sub,
                    )
                }
            } else {
                AndroidView(
                    factory = page::createSurface,
                    modifier = Modifier.fillMaxSize(),
                    onRelease = { page.close() },
                )
            }
        }
        if (origin != null) FullscreenHint(origin, page::leaveVideo)
    }
}
