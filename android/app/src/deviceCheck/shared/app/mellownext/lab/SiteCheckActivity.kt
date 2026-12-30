package app.mellownext.lab

import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.widget.FrameLayout
import androidx.activity.ComponentActivity
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.lifecycleScope
import kotlin.system.exitProcess
import kotlinx.coroutines.*
import org.mozilla.geckoview.GeckoRuntime

/** A launcher in app.mellownext.checks only. It never accepts a browsing intent. */
class SiteCheckActivity : ComponentActivity() {
    private var active: Job? = null
    private var ending by mutableStateOf(false)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        lifecycleScope.launch {
            val app = application as LabApplication
            val state = app.restartTests.state()
            val filter = app.filterTrial.phase()
            if (!isFinishing && !isDestroyed) showChecks(DeviceChecks(state, filter))
        }
    }

    private fun showChecks(checks: DeviceChecks) {
        val host =
            object : FrameLayout(this) {
                    // Let the renderer paint without giving taps or keys to the test page.
                    override fun dispatchTouchEvent(ev: MotionEvent) = true
                }
                .apply {
                    descendantFocusability = ViewGroup.FOCUS_BLOCK_DESCENDANTS
                    importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
                    excludeForms()
                }
        setBrowserContent {
            MellowTheme("System") {
                if (ending) {
                    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                        CircularProgressIndicator()
                    }
                } else
                    CheckScreen(
                        checks,
                        start = {
                            if (checks.closingTest && !checks.running && !ending) {
                                closeTestProcess()
                            } else if (active?.isCompleted != false && !ending) {
                                active = lifecycleScope.launch {
                                    window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                                    try {
                                        checks.run(host)
                                    } finally {
                                        window.clearFlags(
                                            WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON
                                        )
                                    }
                                }
                            }
                        },
                        stop = { active?.cancel() },
                        copy = { copySensitive(checks.report(Build.VERSION.SDK_INT)) },
                    ) {
                        AndroidView(factory = { host }, Modifier.fillMaxSize())
                    }
            }
        }
    }

    // Only the separate test APK can take this path, after an explicit button press.
    // Leaving an Activity is insufficient. Android may keep both engines in this process.
    private fun closeTestProcess() {
        check(packageName == "app.mellownext.checks")
        ending = true
        val handler = Handler(Looper.getMainLooper())
        val done = Runnable {
            finishAndRemoveTask()
            exitProcess(0)
        }
        val runtime = (application as LabApplication).blocker.runtime
        runtime.delegate = GeckoRuntime.Delegate { handler.post(done) }
        handler.postDelayed(done, 10_000)
        runtime.shutdown()
    }

    override fun onStop() {
        active?.cancel()
        super.onStop()
    }
}

@Composable
internal fun CheckScreen(
    checks: DeviceChecks,
    start: () -> Unit,
    stop: () -> Unit,
    copy: () -> Unit,
    page: @Composable () -> Unit = {},
) {
    val p = LocalShades.current
    val scroll = rememberScrollState()
    LaunchedEffect(checks.running, checks.gestures.stage, scroll.maxValue) {
        if (
            checks.gestures.status == CheckStatus.Running &&
                checks.gestures.stage == GestureStage.Frames
        )
            scroll.scrollTo(scroll.maxValue)
    }
    var copied by remember(checks.selected) { mutableStateOf(false) }
    Box(
        Modifier.fillMaxSize().background(p.wash).safeDrawingPadding(),
        contentAlignment = Alignment.TopCenter,
    ) {
        Column(
            Modifier.widthIn(max = 540.dp).fillMaxWidth().verticalScroll(scroll).padding(22.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Text(
                "Mellow Checks",
                color = p.ink,
                fontSize = 28.sp,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.semantics { heading() },
            )
            BoxWithConstraints(
                Modifier.fillMaxWidth()
                    .selectableGroup()
                    .background(p.edge, RoundedCornerShape(14.dp))
                    .padding(4.dp)
            ) {
                val columns = if (maxWidth < 480.dp * LocalDensity.current.fontScale) 2 else 3
                Column {
                    val groups =
                        listOf(listOf(CheckKind.Local)) +
                            (CheckKind.entries - CheckKind.Local).chunked(columns)
                    for (row in groups) {
                        Row(Modifier.fillMaxWidth()) {
                            for (kind in row) {
                                val chosen = checks.selected == kind
                                Box(
                                    Modifier.weight(1f)
                                        .clip(RoundedCornerShape(11.dp))
                                        .then(
                                            if (chosen) Modifier.background(p.panel) else Modifier
                                        )
                                        .selectable(
                                            chosen,
                                            enabled = checks.canSelect(kind),
                                            role = Role.Tab,
                                        ) {
                                            checks.select(kind)
                                        }
                                        .heightIn(min = 48.dp)
                                        .padding(horizontal = 8.dp),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Text(
                                        kind.title,
                                        textAlign = TextAlign.Center,
                                        fontWeight =
                                            if (chosen) FontWeight.SemiBold else FontWeight.Medium,
                                        color =
                                            if (chosen) p.ink
                                            else if (checks.canSelect(kind)) p.sub else p.quiet,
                                        fontSize = 15.sp,
                                    )
                                }
                            }
                        }
                    }
                }
            }
            if (checks.selected == CheckKind.Local) {
                LocalCard(checks)
            } else if (checks.selected == CheckKind.Filters) {
                val run = checks.filters
                CheckCard(
                    run.version,
                    run.status,
                    run.detail,
                    run.issue?.explanation,
                    null,
                )
                for (sample in run.samples) {
                    CheckCard(sample.step.label, sample.status, sample.summary, null, 0f)
                }
            } else if (checks.selected == CheckKind.Forms) {
                for (line in checks.forms.rows) {
                    CheckCard(line.title, line.status, line.detail, null, null)
                }
            } else if (checks.selected == CheckKind.WebView) {
                val run = checks.webView
                CheckCard(run.version, run.status, run.detail, null, null)
                for ((store, sample) in run.samples) {
                    CheckCard(store.label, sample.webViewStatus, sample.requestSummary, null, 0f)
                }
            } else if (checks.selected == CheckKind.Restart) {
                val restart = checks.restart
                Text(
                    "Check which cookies and site data survive a restart. Closing Mellow Checks leaves your browser open.",
                    color = p.sub,
                )
                CheckCard(
                    restart.title,
                    restart.status,
                    restart.detail,
                    restart.issue?.explanation,
                    restart.fraction,
                    if (checks.closingTest) "Saved" else restart.status.label,
                )
            } else if (checks.selected == CheckKind.Sites) {
                Text(
                    "Check that ordinary Spaces share cookies, local storage and IndexedDB, and that each isolated Space keeps its own site data.",
                    color = p.sub,
                )
                for (row in checks.sites.rows) CheckCard(
                    row.name,
                    row.status,
                    row.detail,
                    row.issue?.explanation,
                    (row.progress.visit - 1).coerceAtLeast(0).toFloat() / visitCount,
                )
            } else {
                Text(
                    "Check that taps and swipes reach both engines, that the two buttons show distinct colors and that linked input pauses before a touch reaches a text field.",
                    color = p.sub,
                )
                val run = checks.gestures
                CheckCard(
                    run.name,
                    run.status,
                    run.detail,
                    run.issue?.explanation,
                    (run.stage?.ordinal ?: 0).toFloat() / GestureStage.entries.size,
                )
            }
            if (checks.running) {
                Text("Keep this app open. Leaving it stops the checks.", color = p.sub)
                OutlinedButton(onClick = stop, modifier = Modifier.fillMaxWidth()) {
                    Text("Stop checks")
                }
                Box(
                    Modifier.fillMaxWidth()
                        .height(
                            if (
                                checks.selected == CheckKind.Input ||
                                    checks.selected == CheckKind.Local
                            )
                                210.dp
                            else 160.dp
                        )
                        .clip(RoundedCornerShape(14.dp))
                        .background(p.panel)
                ) {
                    page()
                }
            } else {
                if (checks.selected == CheckKind.Filters) {
                    if (checks.filters.phase == FilterPhase.Install)
                        Text(
                            "Download uBlock Origin $UBO_VERSION from Mozilla. The extension can read and change ordinary test pages and update its filter lists. It runs only in Mellow Checks. The check removes the test copy before the final visit.",
                            color = p.sub,
                        )
                } else if (!checks.hasReport && checks.selected != CheckKind.Restart)
                    Text(
                        if (checks.selected == CheckKind.Local)
                            "Run four checks with temporary profiles on this device. Restart and uBlock Origin have separate checks."
                        else if (checks.selected == CheckKind.Forms)
                            "Each engine submits an empty form on this device. Only the next link should change the shared tab. The check uses no relay."
                        else if (checks.selected == CheckKind.WebView)
                            "Mellow checks Chromium’s built-in blocking in an ordinary Space and an isolated Space, each with its own test profile."
                        else if (checks.selected == CheckKind.Sites)
                            "Each engine visits a local test page $visitCount times and reloads each page. Mellow Next keeps its own browser profile."
                        else
                            "Both engines use a local test page and temporary profiles. No typing is needed.",
                        color = p.sub,
                    )
                Button(
                    onClick = {
                        copied = false
                        start()
                    },
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        when {
                            checks.selected == CheckKind.Filters -> checks.filters.button
                            checks.selected == CheckKind.Restart -> checks.restart.button
                            checks.hasReport -> "Run again"
                            checks.selected == CheckKind.Local -> "Run four checks"
                            else -> "Run checks"
                        }
                    )
                }
                if (checks.selected == CheckKind.Filters && checks.filters.canRemove)
                    OutlinedButton(
                        onClick = {
                            checks.filters.requestRemoval()
                            start()
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("Remove test extension")
                    }
                if (checks.hasReport) {
                    OutlinedButton(
                        onClick = {
                            copy()
                            copied = true
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(if (copied) "Results copied" else "Copy results")
                    }
                }
            }
        }
    }
}

@Composable
private fun LocalCard(checks: DeviceChecks) {
    val run = checks.local
    val current =
        when (run.current) {
            CheckKind.Sites ->
                checks.sites.rows
                    .firstOrNull { it.status == CheckStatus.Running }
                    ?.let { "${it.name} · ${it.detail}" }
            CheckKind.Forms ->
                checks.forms.rows
                    .firstOrNull { it.status == CheckStatus.Running }
                    ?.let { "${it.title} · ${it.detail}" }
            CheckKind.WebView -> checks.webView.detail
            CheckKind.Input -> checks.gestures.detail
            else -> null
        }
    val lines = localChecks.joinToString("\n") { "${it.title} · ${run.outcome(it).label}" }
    CheckCard(
        "On this device",
        run.status,
        listOfNotNull(lines, current).joinToString("\n\n"),
        null,
        run.results.size.toFloat() / localChecks.size,
    )
}

@Composable
private fun CheckCard(
    name: String,
    status: CheckStatus,
    detail: String,
    issue: String?,
    progress: Float?,
    label: String = status.label,
) {
    val p = LocalShades.current
    Column(
        Modifier.fillMaxWidth()
            .background(p.panel, RoundedCornerShape(16.dp))
            .semantics(mergeDescendants = true) {}
            .padding(18.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(
            Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                name,
                modifier = Modifier.weight(1f),
                fontWeight = FontWeight.SemiBold,
                fontSize = 17.sp,
            )
            Text(
                label,
                fontWeight = FontWeight.Medium,
                color = if (issue != null || status == CheckStatus.Failed) p.error else p.accent,
                fontSize = 14.sp,
            )
        }
        Text(detail, color = p.sub, fontSize = 14.sp, lineHeight = 20.sp)
        issue?.let { Text(it, color = p.error) }
        if (status == CheckStatus.Running) {
            if (progress == null) LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
            else
                LinearProgressIndicator(progress = { progress }, modifier = Modifier.fillMaxWidth())
        }
    }
}
