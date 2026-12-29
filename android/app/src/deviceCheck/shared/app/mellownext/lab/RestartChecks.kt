package app.mellownext.lab

import androidx.compose.runtime.*
import kotlinx.coroutines.*

internal class RestartChecks(initial: RestartPhase = RestartPhase.Empty) {
    var phase by mutableStateOf(initial)
        private set

    var status by mutableStateOf(CheckStatus.Idle)
        private set

    private var verifying by mutableStateOf(false)
    private var engines by mutableStateOf<Map<Engine, UInt>>(emptyMap())
    private var progress by mutableStateOf<RestartProgress?>(null)
    var issue by mutableStateOf<StorageIssue?>(null)
        private set

    val hasReport
        get() = status in listOf(CheckStatus.Passed, CheckStatus.Failed, CheckStatus.Stopped)

    val running
        get() = status == CheckStatus.Running

    val title
        get() = if (phase == RestartPhase.Verify || verifying) "After restart" else "Before restart"

    val button
        get() =
            when (phase) {
                RestartPhase.Verify -> "Check saved data"
                RestartPhase.Close -> "Close Mellow Checks"
                else -> if (hasReport) "Start over" else "Save test data"
            }

    val fraction
        get() =
            progress?.let { restartVisits.indexOf(it.step).toFloat() / restartVisits.size } ?: 0f

    private fun label(engine: Engine): String {
        val major = engines[engine] ?: 0u
        val name = if (engine == Engine.Gecko) "GeckoView" else "Chromium"
        return if (major == 0u) name else "$name $major"
    }

    private val lastVisit
        get() = progress?.let { "${label(it.engine)} · ${it.step.description}" }

    val detail
        get() =
            when (status) {
                CheckStatus.Passed ->
                    buildString {
                        append(
                            "GeckoView kept ordinary site data and started fresh in the isolated and protected Spaces."
                        )
                        if (Engine.Chromium in engines)
                            append(" Chromium restored all four profiles.")
                        else append(" Chromium was unavailable.")
                    }
                CheckStatus.Running,
                CheckStatus.Failed -> lastVisit ?: "Preparing the local site"
                CheckStatus.Stopped -> "The check stopped before it finished."
                else ->
                    when (phase) {
                        RestartPhase.Close ->
                            "Test data saved. Close Mellow Checks, then open it again within 30 minutes of saving."
                        RestartPhase.Verify ->
                            "Mellow Checks has restarted. Check which cookies and site data the engines kept."
                        RestartPhase.Interrupted ->
                            "The last check didn’t finish. Save fresh test data to start over."
                        RestartPhase.Expired ->
                            "The last check expired. Save fresh test data to start over."
                        RestartPhase.Empty ->
                            "Mellow Checks will save test data in two ordinary Spaces, two isolated Spaces and one protected Space."
                    }
            }

    suspend fun run(
        restore: suspend () -> RestartPhase,
        exercise: suspend (RestartPhase, (RestartProgress) -> Unit) -> RestartPhase,
    ) {
        if (phase == RestartPhase.Close || running) return
        val start = phase
        status = CheckStatus.Running
        verifying = start == RestartPhase.Verify
        progress = null
        issue = null
        engines = emptyMap()
        try {
            val end =
                exercise(start) { visit ->
                    val prior = progress
                    val expected =
                        if (prior == null || prior.engine != visit.engine) {
                            check(
                                visit.engine !in engines &&
                                    (prior == null || prior.step == restartVisits.last())
                            )
                            restartVisits.first()
                        } else if (prior.step == visit.step) prior.step
                        else restartVisits[restartVisits.indexOf(prior.step) + 1]
                    check(visit.step == expected)
                    progress = visit
                    engines = engines + (visit.engine to visit.major)
                }
            currentCoroutineContext().ensureActive()
            check(Engine.Gecko in engines && progress?.step == restartVisits.last())
            check(end == if (verifying) RestartPhase.Empty else RestartPhase.Close)
            phase = end
            status = if (verifying) CheckStatus.Passed else CheckStatus.Idle
        } catch (e: CancellationException) {
            status = CheckStatus.Stopped
            throw e
        } catch (e: LinkageError) {
            issue = StorageIssue.Setup
            status = CheckStatus.Failed
        } catch (e: Exception) {
            issue = (e as? StorageFailure)?.issue ?: StorageIssue.Setup
            status = CheckStatus.Failed
        } finally {
            if (status == CheckStatus.Stopped || status == CheckStatus.Failed)
                phase = withContext(NonCancellable) { restore() }
        }
    }

    fun report(sdk: Int): String {
        check(hasReport)
        return listOfNotNull(
                "Mellow Checks · Android API $sdk\n",
                "App restart · $title · ${status.label}",
                engines.keys.takeIf { it.isNotEmpty() }?.joinToString(" + ", transform = ::label),
                detail,
                issue?.explanation,
            )
            .joinToString("\n")
    }
}
