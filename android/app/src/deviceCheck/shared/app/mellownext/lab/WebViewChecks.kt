package app.mellownext.lab

import android.widget.FrameLayout
import androidx.compose.runtime.*
import app.mellownext.core.FilterOutcome
import app.mellownext.core.FilterReport
import java.io.File
import kotlinx.coroutines.*

internal enum class WebViewStore(val label: String) {
    Shared("Ordinary Space"),
    Isolated("Isolated Space"),
}

internal val FilterReport.webViewStatus
    get() =
        when {
            scripts != FilterOutcome.BLOCKED -> CheckStatus.Failed
            worker == FilterOutcome.UNAVAILABLE -> CheckStatus.Unavailable
            worker != FilterOutcome.BLOCKED -> CheckStatus.Failed
            else -> CheckStatus.Passed
        }

internal class WebViewChecks {
    var status by mutableStateOf(CheckStatus.Idle)
        private set

    var issue by mutableStateOf<FilterIssue?>(null)
        private set

    private var current by mutableStateOf<WebViewStore?>(null)
    var samples by mutableStateOf(mapOf<WebViewStore, FilterReport>())
        private set

    val version
        get() = Engine.Chromium.runtimeLabel(Engine.Chromium.runtimeVersion())

    val detail
        get() =
            when {
                status == CheckStatus.Idle ->
                    "Try one direct request and one redirect from each page and its service worker."
                status == CheckStatus.Running -> current?.label ?: "Preparing the local site"
                status == CheckStatus.Stopped -> "The check stopped before it finished."
                issue != null -> requireNotNull(issue).explanation
                status == CheckStatus.Unavailable && samples.isEmpty() ->
                    "This WebView can’t keep separate profiles."
                status == CheckStatus.Unavailable -> "A service worker couldn’t run."
                status == CheckStatus.Passed -> "Both Spaces blocked every test ad request."
                else -> "At least one request got through or the test was incomplete."
            }

    suspend fun measure(store: WebViewStore, visit: suspend () -> FilterReport) {
        check(status == CheckStatus.Running && store.ordinal == samples.size)
        current = store
        val result = visit()
        currentCoroutineContext().ensureActive()
        samples = samples + (store to result)
    }

    suspend fun run(
        available: () -> Boolean,
        exercise: suspend WebViewChecks.() -> Unit,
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
            check(samples.size == WebViewStore.entries.size)
            val outcomes = samples.values.map { it.webViewStatus }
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
                add("$version · WebView blocking · ${status.label}")
                add(detail)
                for ((store, result) in samples) {
                    add("")
                    add("${store.label} · ${result.webViewStatus.label}")
                    add(result.requestSummary)
                }
            }
            .joinToString("\n")
    }
}

// Use the same WebViewClient and service worker client as a browsing tab.
// The engine lab's separate local HTTP transport follows redirects itself.
internal suspend fun WebViewChecks.start(frame: FrameLayout) =
    run({ canCheck(Engine.Chromium) }) {
        withCheckSession(frame) { session, app ->
            val records = StorageRecords(File(app.noBackupFilesDir, "webview-filter-profiles"))
            records.use(app::eraseSites) {
                for (store in WebViewStore.entries) {
                    measure(store) {
                        val isolated = store == WebViewStore.Isolated
                        filterVisit(session, Engine.Chromium, isolated, records, app.filters) { tab, id ->
                            renderFilterPage(frame, session, tab, id, ChromiumPage(tab))
                        }
                    }
                }
            }
        }
    }
