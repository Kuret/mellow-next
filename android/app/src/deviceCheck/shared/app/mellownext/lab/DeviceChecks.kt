package app.mellownext.lab

import android.widget.FrameLayout
import androidx.compose.runtime.*
import kotlinx.coroutines.*

internal enum class CheckKind(val title: String) {
    Sites("Site data"),
    Input("Linked input"),
}

internal class GestureChecks {
    var status by mutableStateOf(CheckStatus.Idle)
        private set

    var stage by mutableStateOf<GestureStage?>(null)
        private set

    var issue by mutableStateOf<GestureIssue?>(null)
        private set

    val name = "Chromium + GeckoView"

    val detail
        get() =
            when (status) {
                CheckStatus.Passed ->
                    "Both engines reported two taps, scrolled both ways and paused at the text field. Both button colors matched the test page."
                CheckStatus.Stopped -> "The check stopped before it finished."
                CheckStatus.Idle -> "Each engine takes a turn leading the comparison."
                CheckStatus.Unavailable -> GestureIssue.Unavailable.explanation
                else ->
                    stage?.let {
                        "Step ${it.ordinal + 1} of ${GestureStage.entries.size} · ${it.task}"
                    } ?: "Preparing the local site"
            }

    suspend fun run(
        available: () -> Boolean,
        exercise: suspend ((GestureStage) -> Unit) -> Unit,
    ) {
        if (status == CheckStatus.Running) return
        stage = null
        issue = null
        status = CheckStatus.Running
        try {
            if (!available()) {
                status = CheckStatus.Unavailable
                return
            }
            exercise { next ->
                check((stage?.ordinal ?: -1) + 1 == next.ordinal)
                stage = next
            }
            currentCoroutineContext().ensureActive()
            check(stage == GestureStage.entries.last())
            status = CheckStatus.Passed
        } catch (e: CancellationException) {
            status = CheckStatus.Stopped
            throw e
        } catch (e: LinkageError) {
            issue = GestureIssue.Setup
            status = CheckStatus.Failed
        } catch (e: Exception) {
            issue = (e as? GestureFailure)?.issue ?: GestureIssue.Setup
            status = CheckStatus.Failed
        }
    }

    // Only the stage and fixed outcomes are safe to share. Never copy a URL or page title.
    fun report(sdk: Int): String {
        check(status != CheckStatus.Idle && status != CheckStatus.Running)
        return listOfNotNull(
                "Mellow Checks · Android API $sdk\n",
                "Linked input · $name · ${status.label}",
                detail,
                issue?.explanation,
            )
            .joinToString("\n")
    }
}

internal class DeviceChecks {
    val sites = SiteChecks()
    val gestures = GestureChecks()
    var selected by mutableStateOf(CheckKind.Sites)
        private set

    val running
        get() = sites.running || gestures.status == CheckStatus.Running

    val hasReport
        get() =
            !running &&
                when (selected) {
                    CheckKind.Sites -> sites.hasReport
                    CheckKind.Input -> gestures.status != CheckStatus.Idle
                }

    fun select(kind: CheckKind) {
        if (!running) selected = kind
    }

    suspend fun run(host: FrameLayout) {
        if (running) return
        when (selected) {
            CheckKind.Sites ->
                sites.run(::canCheck) { engine, next -> checkSiteData(host, engine, next) }
            CheckKind.Input ->
                gestures.run(::canCheckGestures) { progress -> checkGestures(host, progress) }
        }
    }

    fun report(sdk: Int): String {
        check(hasReport)
        return when (selected) {
            CheckKind.Sites -> sites.report(sdk)
            CheckKind.Input -> gestures.report(sdk)
        }
    }
}
