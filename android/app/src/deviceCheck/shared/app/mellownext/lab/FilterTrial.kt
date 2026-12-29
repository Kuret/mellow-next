package app.mellownext.lab

import app.mellownext.core.FilterOutcome
import app.mellownext.core.FilterReport
import java.io.File
import java.io.FileOutputStream
import java.util.UUID
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

internal enum class FilterPhase {
    Install,
    Close,
    Verify,
    Remove,
}

internal enum class FilterStep(val label: String) {
    Install("Installing the signed extension"),
    First("First page after restart"),
    Private("Isolated tab"),
    Remove("Removing the test extension"),
    Control("After removal"),
}

internal data class FilterSample(val step: FilterStep, val report: FilterReport) {
    init {
        require(step in listOf(FilterStep.First, FilterStep.Private, FilterStep.Control))
    }

    val status: CheckStatus
        get() {
            val expected =
                if (step == FilterStep.First) FilterOutcome.BLOCKED else FilterOutcome.ALLOWED
            if (report.scripts != expected || (step != FilterStep.First && report.cosmetic))
                return CheckStatus.Failed
            if (report.worker == FilterOutcome.UNAVAILABLE) {
                // Firefox can disable service workers in private windows.
                return if (step == FilterStep.Private) CheckStatus.Passed
                else CheckStatus.Unavailable
            }
            return if (report.worker == expected) CheckStatus.Passed else CheckStatus.Failed
        }
}

internal interface FilterDevice {
    suspend fun install()

    suspend fun remove()

    suspend fun visit(step: FilterStep): FilterReport
}

private val processMarker = UUID.randomUUID()

/** Keep the test APK's other checks out of the signed extension's lifetime. */
internal class FilterTrial(private val marker: File, private val process: UUID = processMarker) {
    suspend fun phase(): FilterPhase =
        withContext(Dispatchers.IO) {
            if (!marker.exists()) return@withContext FilterPhase.Install
            val owner = runCatching {
                require(marker.length() == 36L)
                val text = marker.readText()
                UUID.fromString(text).also { require(it.toString() == text) }
            }
                .getOrNull()
            when (owner) {
                null -> FilterPhase.Remove
                process -> FilterPhase.Close
                else -> FilterPhase.Verify
            }
        }

    // An empty or partial marker can only request cleanup. Consume the cold
    // run before starting Gecko so a retry never certifies a warm process.
    private suspend fun write(value: String) =
        withContext(Dispatchers.IO) {
            FileOutputStream(marker).use {
                it.write(value.toByteArray())
                it.fd.sync()
            }
        }

    suspend fun run(
        phase: FilterPhase,
        removeOnly: Boolean,
        device: FilterDevice,
        progress: (FilterStep) -> Unit,
        receive: (FilterSample) -> Unit,
    ) = runs.withLock {
        check(phase == phase())
        val install = phase == FilterPhase.Install
        check(!removeOnly || !install)
        check(phase != FilterPhase.Close || removeOnly)
        write("")
        var keep = false
        try {
            if (install) {
                progress(FilterStep.Install)
                device.install()
                currentCoroutineContext().ensureActive()
                write(process.toString())
                keep = true
            } else if (phase == FilterPhase.Verify && !removeOnly) {
                for (step in listOf(FilterStep.First, FilterStep.Private)) {
                    progress(step)
                    receive(FilterSample(step, device.visit(step)))
                }
            }
        } finally {
            if (!keep)
                withContext(NonCancellable) {
                    progress(FilterStep.Remove)
                    device.remove()
                    withContext(Dispatchers.IO) { check(marker.delete()) }
                }
        }
        if (phase == FilterPhase.Verify && !removeOnly) {
            currentCoroutineContext().ensureActive()
            progress(FilterStep.Control)
            receive(FilterSample(FilterStep.Control, device.visit(FilterStep.Control)))
        }
    }

    private companion object {
        val runs = Mutex()
    }
}
