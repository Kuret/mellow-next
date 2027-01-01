package app.mellownext.lab

import android.widget.FrameLayout
import androidx.compose.runtime.*
import app.mellownext.core.FilterOutcome
import app.mellownext.core.FilterReport
import java.io.File
import kotlinx.coroutines.*

internal enum class CheckedSpace(val label: String) {
    Shared("Ordinary Space"),
    Isolated("Isolated Space"),
}

private fun FilterOutcome.label() =
    when (this) {
        FilterOutcome.ALLOWED -> "both reached the server"
        FilterOutcome.BLOCKED -> "both blocked"
        FilterOutcome.DIRECT_ALLOWED -> "only the direct request got through"
        FilterOutcome.REDIRECT_ALLOWED -> "only the redirected request got through"
        FilterOutcome.UNAVAILABLE -> "unavailable"
        FilterOutcome.INVALID,
        FilterOutcome.WAITING -> "incomplete"
    }

internal val FilterReport.requestSummary
    get() = "Scripts · ${scripts.label()}\nService worker · ${worker.label()}"

internal fun FilterReport.status(engine: Engine, space: CheckedSpace) =
        when {
            scripts != FilterOutcome.BLOCKED -> CheckStatus.Failed
            // Firefox can turn service workers off in private windows.
            worker == FilterOutcome.UNAVAILABLE ->
                if (engine == Engine.Gecko && space == CheckedSpace.Isolated) CheckStatus.Passed
                else CheckStatus.Unavailable
            worker != FilterOutcome.BLOCKED -> CheckStatus.Failed
            else -> CheckStatus.Passed
        }

internal class BlockingChecks(val engine: Engine) {
    var status by mutableStateOf(CheckStatus.Idle)
        private set

    var issue by mutableStateOf<FilterIssue?>(null)
        private set

    private var current by mutableStateOf<CheckedSpace?>(null)
    var samples by mutableStateOf(mapOf<CheckedSpace, FilterReport>())
        private set

    val version
        get() = engine.runtimeLabel(engine.runtimeVersion())

    val detail
        get() =
            when {
                status == CheckStatus.Idle ->
                    "Try one direct request and one redirect from each page and its service worker."
                status == CheckStatus.Running -> current?.label ?: "Preparing the local site"
                status == CheckStatus.Stopped -> "The check stopped before it finished."
                issue != null -> requireNotNull(issue).explanation
                status == CheckStatus.Unavailable && samples.isEmpty() ->
                    "This engine can’t keep separate profiles."
                status == CheckStatus.Unavailable -> "A service worker couldn’t run."
                status == CheckStatus.Passed -> "Both Spaces blocked every test ad request."
                else -> "At least one request got through or the test was incomplete."
            }

    suspend fun measure(store: CheckedSpace, visit: suspend () -> FilterReport) {
        check(status == CheckStatus.Running && store.ordinal == samples.size)
        current = store
        val result = visit()
        currentCoroutineContext().ensureActive()
        samples = samples + (store to result)
    }

    suspend fun run(
        available: () -> Boolean,
        exercise: suspend BlockingChecks.() -> Unit,
    ) {
        if (status == CheckStatus.Running) return
        status = CheckStatus.Running
        current = null
        issue = null
        samples = emptyMap()
        try {
            if (!available()) {
                status = CheckStatus.Unavailable
                return
            }
            exercise()
            currentCoroutineContext().ensureActive()
            check(samples.size == CheckedSpace.entries.size)
            val outcomes = samples.map { (space, found) -> found.status(engine, space) }
            status =
                when {
                    CheckStatus.Failed in outcomes -> CheckStatus.Failed
                    CheckStatus.Unavailable in outcomes -> CheckStatus.Unavailable
                    else -> CheckStatus.Passed
                }
        } catch (e: CancellationException) {
            status = CheckStatus.Stopped
            throw e
        } catch (_: LinkageError) {
            issue = FilterIssue.Setup
            status = CheckStatus.Failed
        } catch (e: Exception) {
            issue = (e as? FilterFailure)?.issue ?: FilterIssue.Setup
            status = CheckStatus.Failed
        }
    }

    fun report(sdk: Int) = "Mellow Checks · Android API $sdk\n" + summary()

    fun summary(): String {
        check(status != CheckStatus.Idle && status != CheckStatus.Running)
        return buildList {
                add("$version · Blocking · ${status.label}")
                add(detail)
                for ((store, result) in samples) {
                    add("")
                    add("${store.label} · ${result.status(engine, store).label}")
                    add(result.requestSummary)
                }
            }
            .joinToString("\n")
    }
}

// Use the same tabs, clients and built-in extension as the browser.
// The engine lab's separate local HTTP transport follows redirects itself.
internal suspend fun BlockingChecks.start(frame: FrameLayout) =
    run({ canCheck(engine) }) {
        withCheckSession(frame) { session, app ->
            val records = StorageRecords(File(app.noBackupFilesDir, "blocking-profiles"))
            records.use(app::eraseSites) {
                for (store in CheckedSpace.entries) {
                    measure(store) {
                        val isolated = store == CheckedSpace.Isolated
                        filterVisit(session, engine, isolated, records, app.filters) { tab, id ->
                            val page =
                                if (engine == Engine.Gecko) GeckoPage(tab, app.blocker)
                                else ChromiumPage(tab)
                            renderFilterPage(frame, session, tab, id, page)
                        }
                    }
                }
            }
        }
    }
