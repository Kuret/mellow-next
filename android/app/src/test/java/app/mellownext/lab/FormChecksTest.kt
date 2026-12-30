package app.mellownext.lab

import app.mellownext.core.FormStatus
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test

class FormChecksTest {
    @Test
    fun onlyACompleteRunIncludingTheNextLinkPasses() = runBlocking {
        val checks = DeviceChecks()
        checks.select(CheckKind.Forms)
        assertFalse(checks.hasReport)
        for (stage in FormStatus.entries) {
            checks.forms.run({ it == Engine.Gecko }) { _, sample -> sample(stage) }
            val (gecko, chromium) = checks.forms.rows
            val expected =
                if (stage == FormStatus.PASSED) CheckStatus.Passed else CheckStatus.Failed
            assertEquals(expected, gecko.status)
            assertEquals(CheckStatus.Unavailable, chromium.status)
            assertTrue(checks.hasReport)
        }
        checks.forms.run({ true }) { engine, sample ->
            if (engine == Engine.Gecko) error("https://secret.test/receipt")
            sample(FormStatus.PASSED)
        }
        assertEquals(CheckStatus.Failed, checks.forms.rows.first().status)
        assertEquals(CheckStatus.Passed, checks.forms.rows.last().status)
        assertFalse(checks.report(35).contains("secret"))
        assertFalse(DeviceChecks(filter = FilterPhase.Verify).canSelect(CheckKind.Forms))
    }

    @Test
    fun cleanupAndCancellationCannotLeaveASuccessReport() = runBlocking {
        val checks = DeviceChecks()
        checks.select(CheckKind.Forms)
        checks.forms.run({ true }) { _, sample ->
            sample(FormStatus.PASSED)
            error("cleanup")
        }
        assertTrue(checks.forms.rows.all { it.status == CheckStatus.Failed })
        val job =
            launch(start = CoroutineStart.UNDISPATCHED) {
                checks.forms.run({ true }) { _, sample ->
                    sample(FormStatus.REVIEWING)
                    awaitCancellation()
                }
            }
        assertTrue(checks.running)
        assertFalse(checks.hasReport)
        checks.select(CheckKind.Sites)
        assertEquals(CheckKind.Forms, checks.selected)
        job.cancelAndJoin()
        assertTrue(checks.forms.rows.all { it.status == CheckStatus.Stopped })
        assertTrue(checks.hasReport)
    }
}
