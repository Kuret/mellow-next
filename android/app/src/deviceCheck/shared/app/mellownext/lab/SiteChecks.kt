package app.mellownext.lab

import androidx.compose.runtime.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive

internal enum class CheckStatus(val label: String) {
    Idle("Ready"),
    Running("Checking"),
    Passed("Passed"),
    Unavailable("Unavailable"),
    Failed("Failed"),
    Stopped("Stopped"),
}

internal data class CheckLine(
    val engine: Engine,
    val status: CheckStatus = CheckStatus.Idle,
    val progress: StorageProgress = StorageProgress(),
    val issue: StorageIssue? = null,
) {
    val name
        get() = buildString {
            append(if (engine == Engine.Gecko) "GeckoView" else "Chromium")
            if (progress.major > 0u) append(" ${progress.major}")
        }

    val detail
        get() =
            when (status) {
                CheckStatus.Idle ->
                    if (engine == Engine.Gecko)
                        "Locking an isolated Space clears its GeckoView site data."
                    else "Isolated Spaces can keep site data after locking."
                CheckStatus.Unavailable -> "This WebView can’t keep separate profiles."
                CheckStatus.Passed -> "All $visitCount visits and reloads passed."
                CheckStatus.Stopped -> "The check stopped before it finished."
                CheckStatus.Running,
                CheckStatus.Failed ->
                    progress.step?.let {
                        "Visit ${progress.visit} of $visitCount · ${it.description}"
                    } ?: "Preparing the local site"
            }

    fun display() =
        listOfNotNull("$name · ${status.label}", detail, issue?.explanation).joinToString("\n")
}

internal class SiteChecks {
    var rows by mutableStateOf(Engine.entries.map(::CheckLine))
        private set

    var running by mutableStateOf(false)
        private set

    val hasReport
        get() = !running && rows.none { it.status == CheckStatus.Idle }

    // Only fixed labels, version numbers and check outcomes can enter the clipboard.
    fun report(sdk: Int) = "Mellow Checks · Android API $sdk\n\n" + summary()

    fun summary(): String {
        check(hasReport)
        return rows.joinToString("\n\n") { it.display() }
    }

    suspend fun run(
        available: (Engine) -> Boolean,
        exercise: suspend (Engine, (StorageProgress) -> Unit) -> Unit,
    ) {
        if (running) return
        running = true
        rows = Engine.entries.map(::CheckLine)
        try {
            for (engine in Engine.entries) {
                currentCoroutineContext().ensureActive()
                fun change(update: (CheckLine) -> CheckLine) {
                    rows = rows.map { if (it.engine == engine) update(it) else it }
                }
                try {
                    if (!available(engine)) {
                        change { it.copy(status = CheckStatus.Unavailable) }
                        continue
                    }
                    change { it.copy(status = CheckStatus.Running) }
                    exercise(engine) { step -> change { it.copy(progress = step) } }
                    currentCoroutineContext().ensureActive()
                    check(rows.single { it.engine == engine }.progress.visit == visitCount)
                    change { it.copy(status = CheckStatus.Passed) }
                } catch (e: CancellationException) {
                    throw e
                } catch (e: Exception) {
                    val issue = (e as? StorageFailure)?.issue ?: StorageIssue.Setup
                    change { it.copy(status = CheckStatus.Failed, issue = issue) }
                }
            }
        } finally {
            rows = rows.map {
                if (it.status == CheckStatus.Idle || it.status == CheckStatus.Running)
                    it.copy(status = CheckStatus.Stopped)
                else it
            }
            running = false
        }
    }
}
