package app.mellownext.lab

import androidx.compose.runtime.*
import kotlinx.coroutines.*

internal val localChecks =
    listOf(CheckKind.Gecko, CheckKind.WebView, CheckKind.Sites, CheckKind.Forms, CheckKind.Input)

internal data class CheckResult(val status: CheckStatus, val text: String)

// A group with a missing engine must never count as a complete pass.
internal fun combinedStatus(statuses: List<CheckStatus>) =
    when {
        CheckStatus.Failed in statuses -> CheckStatus.Failed
        CheckStatus.Stopped in statuses -> CheckStatus.Stopped
        CheckStatus.Unavailable in statuses -> CheckStatus.Unavailable
        statuses.isNotEmpty() && statuses.all { it == CheckStatus.Passed } -> CheckStatus.Passed
        else -> CheckStatus.Failed
    }

/** Only completed groups enter the snapshot. Running one again cannot change this report. */
internal class LocalChecks {
    var current by mutableStateOf<CheckKind?>(null)
        private set

    var status by mutableStateOf(CheckStatus.Idle)
        private set

    var results by mutableStateOf<Map<CheckKind, CheckResult>>(emptyMap())
        private set

    val running
        get() = status == CheckStatus.Running

    val hasReport
        get() = !running && status != CheckStatus.Idle

    fun outcome(kind: CheckKind) =
        results[kind]?.status
            ?: when {
                kind == current -> CheckStatus.Running
                status == CheckStatus.Stopped -> CheckStatus.Stopped
                else -> CheckStatus.Idle
            }

    suspend fun run(exercise: suspend (CheckKind) -> CheckResult) {
        if (running) return
        status = CheckStatus.Running
        results = emptyMap()
        try {
            for (kind in localChecks) {
                currentCoroutineContext().ensureActive()
                current = kind
                val result =
                    try {
                        exercise(kind)
                    } catch (e: CancellationException) {
                        throw e
                    } catch (_: LinkageError) {
                        failed()
                    } catch (_: Exception) {
                        failed()
                    }
                currentCoroutineContext().ensureActive()
                results = results + (kind to result)
            }
            status = combinedStatus(results.values.map { it.status })
        } finally {
            current = null
            if (running) status = CheckStatus.Stopped
        }
    }

    private fun failed() = CheckResult(CheckStatus.Failed, "Couldn’t complete this check.")

    fun report(sdk: Int): String {
        check(hasReport)
        return buildList {
                add("Mellow Checks · Android API $sdk · ${status.label}")
                for (kind in localChecks) {
                    val summary = results[kind]?.text
                    add(
                        listOfNotNull("${kind.title} · ${outcome(kind).label}", summary)
                            .joinToString("\n")
                    )
                }
            }
            .joinToString("\n\n")
    }
}
