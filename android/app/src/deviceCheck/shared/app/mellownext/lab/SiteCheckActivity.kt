package app.mellownext.lab

import android.os.Build
import android.os.Bundle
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
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.*

/** A launcher in app.mellownext.checks only. It never accepts a browsing intent. */
class SiteCheckActivity : ComponentActivity() {
    private var active: Job? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val checks = DeviceChecks()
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
                CheckScreen(
                    checks,
                    start = {
                        if (active?.isCompleted != false) {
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
            Row(
                Modifier.fillMaxWidth()
                    .selectableGroup()
                    .background(p.edge, RoundedCornerShape(14.dp))
                    .padding(4.dp)
            ) {
                for (kind in CheckKind.entries) {
                    val chosen = checks.selected == kind
                    Box(
                        Modifier.weight(1f)
                            .clip(RoundedCornerShape(11.dp))
                            .then(if (chosen) Modifier.background(p.panel) else Modifier)
                            .selectable(chosen, enabled = !checks.running, role = Role.Tab) {
                                checks.select(kind)
                            }
                            .heightIn(min = 48.dp)
                            .padding(horizontal = 8.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            kind.title,
                            fontWeight = if (chosen) FontWeight.SemiBold else FontWeight.Medium,
                            color = if (chosen) p.ink else p.sub,
                            fontSize = 15.sp,
                        )
                    }
                }
            }
            if (checks.selected == CheckKind.Sites) {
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
                        .height(if (checks.selected == CheckKind.Input) 210.dp else 160.dp)
                        .clip(RoundedCornerShape(14.dp))
                        .background(p.panel)
                ) {
                    page()
                }
            } else {
                if (!checks.hasReport)
                    Text(
                        if (checks.selected == CheckKind.Sites)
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
                    Text(if (checks.hasReport) "Run again" else "Run checks")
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
private fun CheckCard(
    name: String,
    status: CheckStatus,
    detail: String,
    issue: String?,
    progress: Float,
) {
    val p = LocalShades.current
    Column(
        Modifier.fillMaxWidth()
            .background(p.panel, RoundedCornerShape(16.dp))
            .semantics(mergeDescendants = true) {}
            .padding(18.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text(
                name,
                modifier = Modifier.weight(1f),
                fontWeight = FontWeight.SemiBold,
                fontSize = 17.sp,
            )
            Text(
                status.label,
                fontWeight = FontWeight.Medium,
                color = if (issue != null) p.error else p.accent,
                fontSize = 14.sp,
            )
        }
        Text(detail, color = p.sub, fontSize = 14.sp, lineHeight = 20.sp)
        issue?.let { Text(it, color = p.error) }
        if (status == CheckStatus.Running)
            LinearProgressIndicator(
                progress = { progress },
                modifier = Modifier.fillMaxWidth(),
            )
    }
}
