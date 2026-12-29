package app.mellownext.lab

import app.mellownext.core.FilterOutcome.*
import app.mellownext.core.FilterReport
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test

class FilterChecksTest {
    @Test
    fun certificationNeedsTheControlEvenIfTheFirstRequestWasBlocked() = runBlocking {
        val checks = FilterChecks(FilterPhase.Verify)
        checks.run({ FilterPhase.Install }) { _, _, _, record ->
            record(FilterSample(FilterStep.First, FilterReport(BLOCKED, BLOCKED, true)))
        }
        assertEquals(CheckStatus.Failed, checks.status)
        assertFalse(checks.report(36).contains("https"))
        assertFalse(checks.report(36).contains("127.0.0.1"))
    }

    @Test
    fun resultsCannotIncludeAnExtensionErrorOrAProfilePath() = runBlocking {
        val checks = FilterChecks(FilterPhase.Verify)
        checks.run({ FilterPhase.Remove }) { _, _, _, _ ->
            error("download at https://never.test/ to /data/private/marker")
        }
        assertTrue(checks.hasReport)
        assertEquals(FilterIssue.Setup, checks.issue)
        assertEquals(FilterPhase.Remove, checks.phase)
        assertFalse(checks.report(36).contains("never.test"))
        assertFalse(checks.report(36).contains("/data/"))
        checks.run({ FilterPhase.Install }) { action, _, _, _ ->
            assertEquals(FilterPhase.Remove, action)
        }
        assertFalse(checks.hasReport)
        assertEquals(FilterPhase.Install, checks.phase)
        assertNull(checks.issue)
    }

    @Test
    fun cleanupCanReplaceTheColdCheckWithoutRunningAnyPage() = runBlocking {
        for (start in listOf(FilterPhase.Close, FilterPhase.Verify)) {
            val checks = FilterChecks(start)
            assertTrue(checks.canRemove)
            checks.requestRemoval()
            assertFalse(checks.closing)
            checks.run({ FilterPhase.Install }) { action, remove, _, _ ->
                assertEquals(start, action)
                assertTrue(remove)
            }
            assertFalse(checks.canRemove || checks.hasReport || checks.removeOnly)
        }
    }

    @Test
    fun itDoesNotAcceptAControlThatAnExtensionStillFilters() = runBlocking {
        val checks = FilterChecks(FilterPhase.Verify)
        checks.run({ FilterPhase.Install }) { _, _, _, record ->
            record(FilterSample(FilterStep.First, FilterReport(BLOCKED, BLOCKED, false)))
            record(FilterSample(FilterStep.Private, FilterReport(ALLOWED, UNAVAILABLE, false)))
            record(FilterSample(FilterStep.Control, FilterReport(BLOCKED, BLOCKED, false)))
        }
        assertEquals(CheckStatus.Failed, checks.status)
        assertTrue(checks.report(36).contains("After removal · Failed"))
    }
}
