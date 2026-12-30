package app.mellownext.lab

import app.mellownext.core.FilterOutcome.*
import app.mellownext.core.FilterReport
import java.io.File
import java.util.UUID
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class FilterTrialTest {
    @get:Rule val folder = TemporaryFolder()

    private val marker by lazy { File(folder.root, "filter-check") }
    private val before by lazy { FilterTrial(marker) }
    private val after by lazy { FilterTrial(marker, UUID.randomUUID()) }
    private val steps = mutableListOf<FilterStep>()
    private val results = mutableListOf<FilterSample>()
    private var installed = false
    private var removeFails = false
    private var stop: FilterStep? = null
    private val device =
        object : FilterDevice {
            override suspend fun install() {
                assertFalse(installed)
                installed = true
                if (stop == FilterStep.Install) throw CancellationException()
            }

            override suspend fun remove() {
                check(!removeFails)
                installed = false
            }

            override suspend fun visit(step: FilterStep): FilterReport {
                assertEquals(step != FilterStep.Control, installed)
                if (step == stop) throw CancellationException()
                return when (step) {
                    FilterStep.First -> FilterReport(BLOCKED, BLOCKED, true)
                    FilterStep.Private -> FilterReport(ALLOWED, UNAVAILABLE, false)
                    FilterStep.Control -> FilterReport(ALLOWED, ALLOWED, false)
                    else -> error("Unexpected visit")
                }
            }
        }

    private suspend fun FilterTrial.checkPage(remove: Boolean = false) =
        run(phase(), remove, device, steps::add, results::add)

    @Test
    fun onlyASeparateProcessMayRunTheFirstPage() = runBlocking {
        before.checkPage()
        assertTrue(installed)
        assertEquals(FilterPhase.Close, FilterTrial(marker).phase())
        assertTrue(runCatching { before.checkPage() }.isFailure)
        assertEquals(FilterPhase.Verify, after.phase())
        after.checkPage()
        assertEquals(FilterStep.entries, steps)
        assertEquals(List(3) { CheckStatus.Passed }, results.map { it.status })
        assertFalse(installed)
        assertEquals(FilterPhase.Install, after.phase())
    }

    @Test
    fun cancellationAlwaysRemovesTheTestCopy() = runBlocking {
        for (stage in
            listOf(FilterStep.Install, FilterStep.First, FilterStep.Private, FilterStep.Control)) {
            stop = stage
            val result = runCatching {
                before.checkPage()
                after.checkPage()
            }
            assertTrue(result.exceptionOrNull() is CancellationException)
            assertFalse(installed)
            assertFalse(marker.exists())
        }
    }

    @Test
    fun aStoppedProcessOrFailedRemovalOnlyOffersCleanup() = runBlocking {
        before.checkPage()
        removeFails = true
        assertTrue(runCatching { after.checkPage() }.isFailure)
        assertTrue(installed)
        assertEquals(FilterPhase.Remove, after.phase())
        removeFails = false
        after.checkPage()
        assertFalse(installed)
        assertEquals(1, steps.count { it == FilterStep.First })
        marker.writeText("interrupted")
        assertEquals(FilterPhase.Remove, after.phase())
        after.checkPage()
        before.checkPage()
        before.checkPage(remove = true)
        assertFalse(installed)
        assertFalse(marker.exists())
    }

    @Test
    fun aPassNeedsBothControlsAndThePrivateTabMustStayUnfiltered() {
        fun sample(step: FilterStep, report: FilterReport) = FilterSample(step, report).status
        for (value in listOf(DIRECT_ALLOWED, REDIRECT_ALLOWED, WAITING, INVALID)) {
            assertEquals(
                CheckStatus.Failed,
                sample(FilterStep.First, FilterReport(value, BLOCKED, false)),
            )
            assertEquals(
                CheckStatus.Failed,
                sample(FilterStep.Control, FilterReport(ALLOWED, value, false)),
            )
        }
        assertEquals(
            CheckStatus.Unavailable,
            sample(FilterStep.First, FilterReport(BLOCKED, UNAVAILABLE, false)),
        )
        assertEquals(
            CheckStatus.Unavailable,
            sample(FilterStep.Control, FilterReport(ALLOWED, UNAVAILABLE, false)),
        )
        assertEquals(
            CheckStatus.Failed,
            sample(FilterStep.Private, FilterReport(BLOCKED, UNAVAILABLE, false)),
        )
        assertEquals(
            CheckStatus.Failed,
            sample(FilterStep.Private, FilterReport(ALLOWED, ALLOWED, true)),
        )
        assertEquals(
            CheckStatus.Failed,
            sample(FilterStep.First, FilterReport(BLOCKED, ALLOWED, false)),
        )
        assertEquals(
            CheckStatus.Failed,
            sample(FilterStep.Control, FilterReport(BLOCKED, BLOCKED, false)),
        )
    }
}
