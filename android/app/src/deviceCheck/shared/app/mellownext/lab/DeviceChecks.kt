package app.mellownext.lab

import android.widget.FrameLayout
import androidx.compose.runtime.*
import kotlinx.coroutines.*

internal enum class CheckKind(val title: String) {
    Sites("Site data"),
    Input("Linked input"),
    Restart("Restart"),
    Filters("uBlock Origin"),
    WebView("WebView blocking"),
    Forms("Form privacy"),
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
                    "Both engines reported two taps and scrolled both ways. They paused at the text field and when the buttons had different pressed states. Both button colors matched the test page. Each engine inserted “Café 42” once."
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
    fun report(sdk: Int) = "Mellow Checks · Android API $sdk\n\n" + summary()

    fun summary(): String {
        check(status != CheckStatus.Idle && status != CheckStatus.Running)
        return listOfNotNull(
                "Linked input · $name · ${status.label}",
                detail,
                issue?.explanation,
            )
            .joinToString("\n")
    }
}

internal class DeviceChecks(
    phase: RestartPhase = RestartPhase.Empty,
    filter: FilterPhase = FilterPhase.Install,
) {
    val restart = RestartChecks(phase)
    val filters = FilterChecks(filter)
    val webView = WebViewChecks()
    val forms = FormChecks()
    val sites = SiteChecks()
    val gestures = GestureChecks()
    var selected by
        mutableStateOf(
            when {
                filter != FilterPhase.Install -> CheckKind.Filters
                phase != RestartPhase.Empty -> CheckKind.Restart
                else -> CheckKind.Sites
            }
        )
        private set

    val running
        get() =
            sites.running ||
                gestures.status == CheckStatus.Running ||
                restart.running ||
                filters.running ||
                forms.running ||
                webView.status == CheckStatus.Running

    val closingTest
        get() =
            (selected == CheckKind.Restart && restart.phase == RestartPhase.Close) ||
                (selected == CheckKind.Filters && filters.closing)

    val hasReport
        get() =
            !running &&
                when (selected) {
                    CheckKind.Forms -> forms.hasReport
                    CheckKind.WebView -> webView.status != CheckStatus.Idle
                    CheckKind.Filters -> filters.hasReport
                    CheckKind.Restart -> restart.hasReport
                    CheckKind.Sites -> sites.hasReport
                    CheckKind.Input -> gestures.status != CheckStatus.Idle
                }

    fun canSelect(kind: CheckKind) =
        !running && (filters.phase == FilterPhase.Install || kind == CheckKind.Filters)

    fun select(kind: CheckKind) {
        if (canSelect(kind)) selected = kind
    }

    suspend fun run(host: FrameLayout) {
        if (running) return
        when (selected) {
            CheckKind.Forms ->
                forms.run(::canCheckForms) { engine, next -> checkFormPrivacy(host, engine, next) }
            CheckKind.WebView -> webView.start(host)
            CheckKind.Filters -> {
                val trial = (host.context.applicationContext as LabApplication).filterTrial
                filters.run(trial::phase) { phase, remove, update, record ->
                    checkFilters(host, phase, remove, update, record)
                }
            }
            CheckKind.Restart -> {
                val storage = (host.context.applicationContext as LabApplication).restartTests
                restart.run(storage::state) { stage, update -> checkRestart(host, stage, update) }
            }
            CheckKind.Sites ->
                sites.run(::canCheck) { engine, next -> checkSiteData(host, engine, next) }
            CheckKind.Input ->
                gestures.run(::canCheckGestures) { progress -> checkGestures(host, progress) }
        }
    }

    fun report(sdk: Int): String {
        check(hasReport)
        return when (selected) {
            CheckKind.Forms -> forms.report(sdk)
            CheckKind.WebView -> webView.report(sdk)
            CheckKind.Filters -> filters.report(sdk)
            CheckKind.Restart -> restart.report(sdk)
            CheckKind.Sites -> sites.report(sdk)
            CheckKind.Input -> gestures.report(sdk)
        }
    }
}
