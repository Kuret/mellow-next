package app.mellownext.lab

import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test

class GestureChecksTest {
    @Test
    fun onlyACompleteRunOfBothEnginesCanPass() = runBlocking {
        val checks = DeviceChecks()
        checks.select(CheckKind.Input)
        val trial = checks.gestures
        trial.run({ false }) { fail() }
        assertEquals(CheckStatus.Unavailable, trial.status)
        assertFalse(checks.report(35).contains("Passed"))
        trial.run({ true }) { it(GestureStage.Load) }
        assertEquals(CheckStatus.Failed, trial.status)
        trial.run({ true }) { it(GestureStage.SecondField) }
        assertEquals(CheckStatus.Failed, trial.status)
        trial.run({ true }) { each -> GestureStage.entries.forEach(each) }
        assertEquals(CheckStatus.Passed, trial.status)
        assertTrue(checks.report(35).contains("Passed"))
        assertNull(trial.issue)
    }

    @Test
    fun neverSharesAnExceptionOrRendererText() = runBlocking {
        val trial = GestureChecks()
        trial.run({ true }) { each ->
            each(GestureStage.Load)
            error("https://private.example title")
        }
        assertFalse(trial.report(36).contains("private"))
        assertEquals(GestureIssue.Setup, trial.issue)
        trial.run({ true }) { each ->
            each(GestureStage.Load)
            each(GestureStage.FirstTap)
            throw GestureFailure(GestureIssue.Tap)
        }
        assertTrue(trial.report(36).contains("Step 2 of ${GestureStage.entries.size}"))
        assertTrue(trial.report(36).contains(GestureIssue.Tap.explanation))
    }

    @Test
    fun aStoppedCheckCannotSwitchPagesOrSharePriorResults() = runBlocking {
        val checks = DeviceChecks()
        checks.select(CheckKind.Input)
        val trial = checks.gestures
        trial.run({ true }) { each -> GestureStage.entries.forEach(each) }
        val started = CompletableDeferred<Unit>()
        val pending = launch {
            trial.run({ true }) { each ->
                each(GestureStage.Load)
                started.complete(Unit)
                awaitCancellation()
            }
        }
        started.await()
        assertTrue(checks.running)
        assertFalse(checks.hasReport)
        assertThrows(IllegalStateException::class.java) { checks.report(34) }
        trial.run({ true }) { fail() }
        checks.select(CheckKind.Sites)
        assertEquals(CheckKind.Input, checks.selected)
        pending.cancelAndJoin()
        assertEquals(CheckStatus.Stopped, trial.status)
        assertFalse(checks.report(34).contains("Passed"))
        checks.select(CheckKind.Sites)
        assertFalse(checks.hasReport)
    }
}
