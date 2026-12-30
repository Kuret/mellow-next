package app.mellownext.lab

import androidx.compose.runtime.*
import app.mellownext.core.FilterOutcome
import app.mellownext.core.FilterReport
import kotlinx.coroutines.*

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

internal val FilterSample.summary
    get() =
        report.requestSummary + if (report.cosmetic) "\nSample ad hidden" else "\nSample ad visible"

internal class FilterChecks(initial: FilterPhase = FilterPhase.Install) {
    var phase by mutableStateOf(initial)
        private set

    var status by mutableStateOf(CheckStatus.Idle)
        private set

    var issue by mutableStateOf<FilterIssue?>(null)
        private set

    var progress by mutableStateOf<FilterStep?>(null)
        private set

    var samples by mutableStateOf(listOf<FilterSample>())
        private set

    var removeOnly by mutableStateOf(false)
        private set

    private var removed by mutableStateOf(false)

    val running
        get() = status == CheckStatus.Running

    val hasReport
        get() = !running && status != CheckStatus.Idle

    val closing
        get() = phase == FilterPhase.Close && !removeOnly

    val canRemove
        get() = !running && phase in listOf(FilterPhase.Close, FilterPhase.Verify)

    val version
        get() = Engine.Gecko.runtimeLabel(Engine.Gecko.runtimeVersion())

    val button
        get() =
            when (phase) {
                FilterPhase.Install -> "Install uBlock Origin for this test"
                FilterPhase.Close -> "Close Mellow Checks"
                FilterPhase.Verify -> "Check first page"
                FilterPhase.Remove -> "Remove test extension"
            }

    val detail
        get() =
            when {
                running -> progress?.label ?: "Preparing the local site"
                phase == FilterPhase.Remove ->
                    "The last check didn’t finish. Remove the test extension before running another check."
                phase == FilterPhase.Close ->
                    "Test extension installed. Close Mellow Checks, then open it again from the launcher to test the first page after restart."
                phase == FilterPhase.Verify ->
                    "Mellow Checks has restarted. Tap Check first page. The check loads the first local page with uBlock Origin, then an isolated tab, then a page after removal."
                removed -> "Test extension removed."
                status == CheckStatus.Stopped -> "The check stopped before it finished."
                status == CheckStatus.Passed ->
                    "Only the ordinary page with uBlock Origin blocked the test requests."
                status == CheckStatus.Unavailable ->
                    "The service worker was unavailable. The script results are shown below."
                status == CheckStatus.Failed -> "The check failed."
                else ->
                    "Test direct requests and redirects from a page and its service worker after restarting Mellow Checks."
            }

    fun requestRemoval() {
        if (canRemove) removeOnly = true
    }

    private fun verdict(): CheckStatus {
        check(
            samples.map { it.step } ==
                listOf(FilterStep.First, FilterStep.Private, FilterStep.Control)
        )
        return when {
            samples.any { it.status == CheckStatus.Failed } -> CheckStatus.Failed
            samples.any { it.status == CheckStatus.Unavailable } -> CheckStatus.Unavailable
            else -> CheckStatus.Passed
        }
    }

    suspend fun run(
        restore: suspend () -> FilterPhase,
        exercise:
            suspend (FilterPhase, Boolean, (FilterStep) -> Unit, (FilterSample) -> Unit) -> Unit,
    ) {
        if (running || closing) return
        val before = phase
        status = CheckStatus.Running
        issue = null
        progress = null
        samples = emptyList()
        removed = false
        try {
            exercise(before, removeOnly, { progress = it }, { samples = samples + it })
            currentCoroutineContext().ensureActive()
            phase = restore()
            check(
                phase ==
                    if (before == FilterPhase.Install) FilterPhase.Close else FilterPhase.Install
            )
            removed = removeOnly || before == FilterPhase.Remove
            status = if (before == FilterPhase.Verify && !removed) verdict() else CheckStatus.Idle
        } catch (e: CancellationException) {
            status = CheckStatus.Stopped
            throw e
        } catch (e: LinkageError) {
            issue = FilterIssue.Setup
            status = CheckStatus.Failed
        } catch (e: Exception) {
            issue = (e as? FilterFailure)?.issue ?: FilterIssue.Setup
            status = CheckStatus.Failed
        } finally {
            removeOnly = false
            if (status == CheckStatus.Stopped || status == CheckStatus.Failed)
                phase = withContext(NonCancellable) { restore() }
        }
    }

    fun report(sdk: Int): String {
        check(hasReport)
        return buildList {
                add("Mellow Checks · Android API $sdk")
                add("$version · uBlock Origin $UBO_VERSION · ${status.label}")
                add(detail)
                issue?.let { add(it.explanation) }
                for (sample in samples) {
                    add("")
                    add("${sample.step.label} · ${sample.status.label}")
                    add(sample.summary)
                }
            }
            .joinToString("\n")
    }
}
