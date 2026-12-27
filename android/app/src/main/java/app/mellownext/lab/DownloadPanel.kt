package app.mellownext.lab

import android.text.format.Formatter
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

@Composable
internal fun BoxWithConstraintsScope.DownloadPanel(state: BrowserState, file: OfferedFile) {
    val scope = rememberCoroutineScope()
    val app = LocalContext.current.applicationContext
    // Keyed to the live offer. A result returned after the owning tab
    // closes or the process restarts has no authority over a later file.
    val create =
        rememberLauncherForActivityResult(
            ActivityResultContracts.CreateDocument("application/octet-stream")
        ) { uri ->
            if (uri == null) state.downloads.cancel(file)
            else scope.launch { state.downloads.save(file) { saveDocument(app, uri, it) } }
        }
    val phase = file.phase
    LaunchedEffect(file, phase) {
        if (phase != SavePhase.Writing) {
            delay(90_000)
            if (state.downloads.active === file && phase == file.phase) {
                state.downloads.cancel(file)
                state.message = "The download expired. Open the link again to retry."
            }
        }
    }
    val p = LocalShades.current
    val context = LocalContext.current
    val shape = RoundedCornerShape(20.dp)
    val reviewing = phase == SavePhase.Review
    val writing = phase == SavePhase.Writing
    val length = file.length?.let { Formatter.formatShortFileSize(context, it) }
    val current = if (writing) Formatter.formatShortFileSize(context, file.written) else null
    val info =
        when {
            current != null && length != null -> "$current of $length"
            current != null -> "$current received"
            else -> length ?: "Size unknown"
        }
    val cancel = { state.downloads.cancel(file) }
    BackHandler(enabled = !writing) { cancel() }
    if (!writing) Backdrop(.37f, cancel)
    val place =
        when {
            writing -> Alignment.TopCenter
            state.wide -> Alignment.Center
            else -> Alignment.BottomCenter
        }
    Surface(
        modifier =
            Modifier.align(place)
                .padding(10.dp)
                .widthIn(max = 414.dp)
                .fillMaxWidth()
                .heightIn(max = maxHeight * .94f)
                .border(1.dp, p.edge, shape)
                .semantics { paneTitle = "Download" },
        shape = shape,
        shadowElevation = 14.dp,
        color = p.panel,
    ) {
        Column(
            Modifier.verticalScroll(rememberScrollState())
                .padding(
                    start = 19.dp,
                    end = 15.dp,
                    top = if (writing) 10.dp else 19.dp,
                    bottom = if (writing) 10.dp else 8.dp,
                )
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                Box(
                    Modifier.size(42.dp).background(p.line, RoundedCornerShape(14.dp)),
                    contentAlignment = Alignment.Center,
                ) {
                    Glyph(R.drawable.ic_download, size = 22.dp, color = p.accent)
                }
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        file.details.name,
                        color = p.ink,
                        fontWeight = FontWeight.SemiBold,
                        fontSize = 16.sp,
                        maxLines = if (writing) 1 else 4,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(info, color = p.sub, fontSize = 13.sp)
                }
                if (writing) Tool(R.drawable.ic_x, "Cancel download", click = cancel)
            }
            if (writing) {
                Spacer(Modifier.height(9.dp))
                if (file.length != null && file.length > 0) {
                    LinearProgressIndicator(
                        progress = { file.written.toFloat() / file.length },
                        modifier = Modifier.fillMaxWidth(),
                        color = p.accent,
                        trackColor = p.line,
                    )
                } else
                    LinearProgressIndicator(
                        modifier = Modifier.fillMaxWidth(),
                        color = p.accent,
                        trackColor = p.line,
                    )
            } else {
                Text(
                    file.details.origin,
                    Modifier.padding(top = 17.dp, bottom = 8.dp),
                    color = if (file.details.origin.startsWith("https://")) p.ink else p.error,
                    fontSize = 14.sp,
                )
                if (state.separate)
                    Text(
                        "The file will be saved outside this Space.",
                        Modifier.padding(bottom = 9.dp),
                        color = p.sub,
                        fontSize = 14.sp,
                    )
                HorizontalDivider(color = p.line)
                Row(
                    Modifier.fillMaxWidth().padding(top = 3.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.End,
                ) {
                    TextButton(onClick = cancel) { Text("Cancel", color = p.sub) }
                    TextButton(
                        enabled = reviewing,
                        onClick = {
                            if (state.downloads.choose(file)) {
                                runCatching { create.launch(file.details.name) }
                                    .onFailure {
                                        state.downloads.cancel(file)
                                        state.message = "No file picker is available."
                                    }
                            }
                        },
                    ) {
                        Text("Choose location…", color = if (reviewing) p.accent else p.quiet)
                    }
                }
            }
        }
    }
}
