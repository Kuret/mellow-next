package app.mellownext.lab

import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test

class RestartChecksTest {
    @Test
    fun writingBothProfilesNeverCountsAsPassing() = runBlocking {
        val test = RestartChecks()
        test.run({ error("no failure") }) { phase, next ->
            assertEquals(RestartPhase.Empty, phase)
            assertFalse(test.hasReport)
            complete(next)
            RestartPhase.Close
        }
        assertFalse(test.hasReport)
        assertTrue(runCatching { test.report(35) }.isFailure)
        test.run({ error("no failure") }) { _, _ -> error("already saved") }
        assertEquals(RestartPhase.Close, test.phase)
        val again = RestartChecks(RestartPhase.Verify)
        again.run({ error("no failure") }) { phase, next ->
            assertEquals(RestartPhase.Verify, phase)
            complete(next)
            RestartPhase.Empty
        }
        assertTrue(again.hasReport)
        val report = again.report(35)
        assertTrue(report.contains("GeckoView 162 + Chromium 158"))
        assertTrue(report.contains("Passed"))
        assertTrue(report.contains("After restart"))
        assertEquals(RestartPhase.Empty, again.phase)
    }

    private fun complete(next: (RestartProgress) -> Unit) {
        for (engine in Engine.entries) for (step in restartVisits) {
            next(RestartProgress(engine, step, 0u))
            next(RestartProgress(engine, step, if (engine == Engine.Gecko) 162u else 158u))
        }
    }

    @Test
    fun reportsExcludePathsAndRejectSkippedVisits() = runBlocking {
        val test = RestartChecks(RestartPhase.Verify)
        test.run({ RestartPhase.Empty }) { _, next ->
            next(RestartProgress(Engine.Gecko, StorageStep.First, 162u))
            throw IllegalStateException("profile 127.0.0.1:53412 secret")
        }
        assertEquals(CheckStatus.Failed, test.status)
        assertFalse(test.report(36).contains("secret"))
        assertFalse(test.report(36).contains("127.0.0.1"))
        assertTrue(test.report(36).contains("After restart"))
        test.run({ RestartPhase.Empty }) { _, next ->
            next(RestartProgress(Engine.Gecko, StorageStep.Password, 0u))
            RestartPhase.Close
        }
        assertEquals(CheckStatus.Failed, test.status)
        assertTrue(test.report(36).contains("Before restart"))
    }

    @Test
    fun stopAfterClaimRequiresNewPreparation() = runBlocking {
        val test = RestartChecks(RestartPhase.Verify)
        val task =
            launch(start = CoroutineStart.UNDISPATCHED) {
                test.run({ RestartPhase.Empty }) { _, next ->
                    next(RestartProgress(Engine.Gecko, StorageStep.First, 0u))
                    awaitCancellation()
                }
            }
        assertTrue(test.running)
        task.cancelAndJoin()
        assertTrue(test.report(35).contains("Stopped"))
        assertEquals(RestartPhase.Empty, test.phase)
    }
}
