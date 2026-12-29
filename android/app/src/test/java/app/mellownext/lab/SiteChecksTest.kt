package app.mellownext.lab

import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test

class SiteChecksTest {
    @Test
    fun skippedWebViewCannotPass() = runBlocking {
        val checks = SiteChecks()
        assertFalse(checks.hasReport)
        checks.run({ it == Engine.Gecko }) { engine, next ->
            assertEquals(Engine.Gecko, engine)
            assertFalse(checks.hasReport)
            next(StorageProgress(StorageStep.Last, 162u))
        }
        assertTrue(checks.hasReport)
        assertEquals(
            listOf(CheckStatus.Passed, CheckStatus.Unavailable),
            checks.rows.map { it.status },
        )
        assertTrue(checks.report(36).contains("GeckoView 162"))
    }

    @Test
    fun failuresKeepTheVisitButNeverCopyPageContent() = runBlocking {
        val checks = SiteChecks()
        checks.run({ true }) { engine, next ->
            if (engine == Engine.Gecko) {
                next(StorageProgress(StorageStep.PasswordUnlocked, 162u))
                throw StorageFailure(StorageIssue.Crossed)
            }
            error("Sensitive data https://example.invalid/")
        }
        val text = checks.report(35)
        assertFalse(text.contains("Sensitive"))
        assertFalse(text.contains("https"))
        assertTrue(text.contains("Visit 12 of 16"))
        assertTrue(text.contains(StorageIssue.Crossed.explanation))
        assertEquals(listOf(StorageIssue.Crossed, StorageIssue.Setup), checks.rows.map { it.issue })
        checks.run({ true }) { _, next -> next(StorageProgress(StorageStep.First)) }
        assertTrue(checks.rows.all { it.status == CheckStatus.Failed })
    }

    @Test
    fun cancellingInterruptsTheActiveEngineAndSkipsTheNext() = runBlocking {
        val checks = SiteChecks()
        val started = CompletableDeferred<Unit>()
        val job = launch {
            checks.run({ true }) { engine, _ ->
                assertEquals(Engine.Gecko, engine)
                started.complete(Unit)
                awaitCancellation()
            }
        }
        started.await()
        assertTrue(checks.running)
        checks.run({ true }) { _, _ -> fail() }
        job.cancelAndJoin()
        assertTrue(checks.rows.all { it.status == CheckStatus.Stopped })
        assertFalse(checks.running)
        checks.run({ true }) { _, next -> next(StorageProgress(StorageStep.Last)) }
        assertTrue(checks.rows.all { it.status == CheckStatus.Passed })
    }
}
