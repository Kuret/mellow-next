package app.mellownext.lab

import android.text.format.Formatter
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay

@Composable
internal fun UpdatePanel(updates: MobileUpdates, settings: () -> Unit) {
    DisposableEffect(updates) { onDispose(updates::close) }
    val step = updates.step
    val apk = updates.offer
    val channel = if (BuildConfig.PREVIEW_RELEASE) "Preview" else "Stable"
    Note("Mellow Next · $channel · Build ${updates.installed}")
    Column(Modifier.semantics { liveRegion = LiveRegionMode.Polite }) {
        when (step) {
            UpdateStep.Idle ->
                Note("Check for a newer build. You can review its size before downloading.")
            UpdateStep.Checking -> Note("Checking for updates…")
            UpdateStep.Current -> Note("You’re up to date.")
            UpdateStep.Available -> Note("Build ${apk?.build} is available.")
            UpdateStep.Downloading -> DownloadProgress(updates)
            UpdateStep.Verifying -> Note("Checking the app signature and device compatibility…")
            UpdateStep.Ready ->
                Note(
                    "Build ${apk?.build} passed verification. Save the APK to install it later. Closing this menu discards the download."
                )
            UpdateStep.Choosing -> Note("Choose where to save the APK.")
            UpdateStep.Saving -> Note("Saving the APK…")
            UpdateStep.Saved ->
                Note(
                    "Build ${apk?.build} saved. Open the APK in your files app to review and install the update."
                )
            UpdateStep.CheckFailed ->
                Note(
                    "Couldn’t verify the latest release. Check your connection and your device’s date and time, then try again."
                )
            UpdateStep.DownloadFailed ->
                Note("The download failed or the release changed. Check for updates again.")
            UpdateStep.InvalidPackage ->
                Note("The APK didn’t match this app or this device. Mellow Next discarded it.")
            UpdateStep.SaveFailed ->
                Note(
                    "Couldn’t save the verified APK. Check for updates again, then download and choose a new file."
                )
            UpdateStep.Cancelling -> Note("Cancelling…")
        }
    }
    when (step) {
        UpdateStep.Available -> {
            val available = requireNotNull(apk)
            val size = Formatter.formatShortFileSize(LocalContext.current, available.bytes)
            Option(
                R.drawable.ic_download,
                "Download build ${available.build}",
                size,
                run = updates::download,
            )
        }
        UpdateStep.Checking,
        UpdateStep.Downloading,
        UpdateStep.Verifying,
        UpdateStep.Saving -> Option(R.drawable.ic_x, "Cancel", run = updates::cancel)
        UpdateStep.Ready,
        UpdateStep.Choosing ->
            key(updates, apk) {
                val create =
                    rememberLauncherForActivityResult(
                        ActivityResultContracts.CreateDocument(
                            "application/vnd.android.package-archive"
                        ),
                        updates::chosen,
                    )
                if (step == UpdateStep.Ready) {
                    Option(R.drawable.ic_folder_input, "Save APK…") {
                        updates.choose()?.let {
                            try {
                                create.launch(it)
                            } catch (_: RuntimeException) {
                                updates.chosen(null)
                            }
                        }
                    }
                }
            }
        UpdateStep.Cancelling,
        UpdateStep.Saved -> Unit
        else -> Option(R.drawable.ic_refresh_cw, "Check for updates", run = updates::checkNow)
    }
    Option(R.drawable.ic_corner_left_up, "Settings", run = settings)
}

@Composable
private fun DownloadProgress(updates: MobileUpdates) {
    var percent by remember(updates) { mutableIntStateOf(0) }
    LaunchedEffect(updates) {
        while (updates.step == UpdateStep.Downloading) {
            percent = maxOf(percent, updates.percent())
            delay(180)
        }
    }
    val p = LocalShades.current
    Note("Downloading build ${updates.offer?.build} · $percent%")
    LinearProgressIndicator(
        progress = { percent / 100f },
        modifier = Modifier.fillMaxWidth().padding(horizontal = 11.dp, vertical = 6.dp),
        color = p.accent,
        trackColor = p.line,
    )
}
