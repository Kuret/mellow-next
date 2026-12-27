package app.mellownext.lab

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.text.format.Formatter
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContract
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
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

// The site may ask for one or several files. All other fields, including
// the initial directory, title and any supplied Intent, stay with the site.
internal class PickDocuments : ActivityResultContract<Boolean, List<Uri>?>() {
    override fun createIntent(context: Context, input: Boolean) =
        Intent(Intent.ACTION_OPEN_DOCUMENT)
            .addCategory(Intent.CATEGORY_OPENABLE)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            .setType("*/*")
            .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, input)

    override fun parseResult(resultCode: Int, intent: Intent?): List<Uri>? {
        if (resultCode != Activity.RESULT_OK || intent == null) return null
        val clips = intent.clipData
        if (clips == null) return intent.data?.let(::listOf)
        if (clips.itemCount !in 1..uploadLimits.maxFiles.toInt()) return emptyList()
        return (0 until clips.itemCount).map { clips.getItemAt(it).uri ?: return emptyList() }
    }
}

@Composable
internal fun UploadPanel(state: BrowserState, files: SiteUploads, request: FileRequest) {
    val p = LocalShades.current
    val app = LocalContext.current.applicationContext
    val scope = rememberCoroutineScope()
    val cancel = { files.cancel(request) }
    val stage = request.stage
    val copies = request.copies
    val launch =
        rememberLauncherForActivityResult(remember { PickDocuments() }) { result ->
            if (result == null) cancel()
            else
                scope.launch {
                    if (files.current !== request) return@launch
                    val read =
                        files.read(request, result.size, { UploadCache.directory(app) }) {
                            openDocument(app, result[it])
                        }
                    if (!read)
                        state.message =
                            "Couldn’t read the selection. Choose files with usable names, up to 256 MiB in total."
                }
        }
    DisposableEffect(request) { onDispose { files.cancel(request) } }
    LaunchedEffect(request) {
        delay(180_000)
        cancel()
    }
    var ready by remember(stage) { mutableStateOf(false) }
    LaunchedEffect(stage) {
        delay(250)
        ready = true
    }
    val share = stage == UploadStage.Review
    val choose = stage == UploadStage.Request
    val plural = copies?.entries?.let { it.size > 1 } ?: request.multiple
    Dialog(
        onDismissRequest = cancel,
        properties =
            DialogProperties(
                securePolicy = SecureFlagPolicy.SecureOn,
                usePlatformDefaultWidth = false,
            ),
    ) {
        Surface(
            Modifier.padding(16.dp).widthIn(max = 428.dp).fillMaxWidth().semantics {
                paneTitle = "File request"
            },
            shape = RoundedCornerShape(22.dp),
            color = p.panel,
            shadowElevation = 17.dp,
        ) {
            Column(
                Modifier.padding(18.dp).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        "File request",
                        fontSize = 13.sp,
                        color = p.accent,
                        fontWeight = FontWeight.Medium,
                    )
                    Text(
                        request.origin,
                        Modifier.semantics { heading() },
                        fontSize = 15.sp,
                        color = p.ink,
                        fontWeight = FontWeight.SemiBold,
                    )
                }
                HorizontalDivider(color = p.line)
                if (share && copies != null) {
                    val count = copies.entries.size
                    val label = if (plural) "$count files" else "1 file"
                    Text(
                        "$label · ${Formatter.formatShortFileSize(app, copies.size)}",
                        color = p.ink,
                        fontSize = 15.sp,
                    )
                    Surface(color = p.top, shape = RoundedCornerShape(12.dp)) {
                        Column(
                            Modifier.fillMaxWidth()
                                .heightIn(max = 190.dp)
                                .verticalScroll(rememberScrollState())
                                .padding(12.dp),
                            verticalArrangement = Arrangement.spacedBy(9.dp),
                        ) {
                            for (entry in copies.entries) {
                                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                                    Text(
                                        entry.file.name,
                                        Modifier.weight(1f),
                                        color = p.ink,
                                        fontSize = 14.sp,
                                    )
                                    Text(
                                        Formatter.formatShortFileSize(app, entry.bytes),
                                        color = p.quiet,
                                        fontSize = 13.sp,
                                    )
                                }
                            }
                        }
                    }
                    Text(
                        "This page or a site embedded in it can read and keep a copy of your selection.",
                        color = p.ink,
                        fontSize = 15.sp,
                    )
                } else if (choose) {
                    val howMany =
                        if (plural)
                            "Choose up to ${uploadLimits.maxFiles} files. You can check the names and sizes before sharing."
                        else "Choose one file. You can check the name and size before sharing."
                    Text(
                        howMany,
                        color = p.ink,
                        fontSize = 15.sp,
                    )
                } else {
                    Text(
                        when {
                            stage != UploadStage.Reading -> "Waiting for the file picker…"
                            request.count == 1 -> "Preparing a temporary copy…"
                            else -> "Preparing temporary copies…"
                        },
                        color = p.quiet,
                        fontSize = 15.sp,
                    )
                    if (stage == UploadStage.Reading)
                        LinearProgressIndicator(Modifier.fillMaxWidth(), color = p.accent)
                }
                Row(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                ) {
                    TextButton(onClick = cancel) { Text("Cancel", color = p.ink) }
                    if (share || choose) {
                        Button(
                            enabled = ready,
                            colors =
                                ButtonDefaults.buttonColors(
                                    containerColor = p.accent,
                                    contentColor = p.panel,
                                ),
                            onClick = {
                                if (ready && share) files.share(request)
                                else if (ready && choose && files.choose(request))
                                    runCatching { launch.launch(request.multiple) }
                                        .onFailure {
                                            cancel()
                                            state.message = "No file picker is available."
                                        }
                            },
                        ) {
                            Text(
                                when {
                                    share && plural -> "Share files"
                                    share -> "Share file"
                                    plural -> "Choose files…"
                                    else -> "Choose file…"
                                }
                            )
                        }
                    }
                }
            }
        }
    }
}
