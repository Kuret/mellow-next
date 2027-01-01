package app.mellownext.lab

import app.mellownext.core.FilterOutcome.BLOCKED
import app.mellownext.core.FilterReport
import app.mellownext.core.FormStatus
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test

internal suspend fun DeviceChecks.completeLocalCheck(kind: CheckKind) {
    when (kind) {
        CheckKind.Sites ->
            sites.run({ true }) { _, next ->
                next(StorageProgress(StorageStep.Last, 162u))
            }
        CheckKind.Forms -> forms.run({ true }) { _, next -> next(FormStatus.PASSED) }
        CheckKind.WebView,
        CheckKind.Gecko ->
            (if (kind == CheckKind.Gecko) gecko else webView).run({ true }) {
                for (space in CheckedSpace.entries) measure(space) {
                    FilterReport(BLOCKED, BLOCKED, false)
                }
            }
        CheckKind.Input -> gestures.run({ true }) { each -> GestureStage.entries.forEach(each) }
        else -> fail("Restart needs a separate action.")
    }
}

class LocalChecksTest {
    @Test
    fun localGroupsProduceOneStableReport() = runBlocking {
        val checks = DeviceChecks()
        assertEquals(CheckKind.Local, checks.selected)
        assertFalse(checks.hasReport)
        val seen = mutableListOf<CheckKind>()
        checks.runLocal { kind ->
            assertTrue(checks.running)
            assertFalse(checks.hasReport)
            checks.select(CheckKind.Restart)
            assertEquals(CheckKind.Local, checks.selected)
            assertEquals(kind, checks.local.current)
            checks.runLocal { fail() }
            seen.add(kind)
            checks.completeLocalCheck(kind)
        }
        assertEquals(
            localChecks,
            seen,
        )
        assertTrue(checks.hasReport)
        assertEquals(CheckStatus.Passed, checks.local.status)
        val report = checks.report(35)
        assertEquals(1, Regex("Mellow Checks").findAll(report).count())
        assertTrue(report.endsWith("Build ${app.mellownext.core.buildLabel()}"))
        for (kind in seen) assertTrue(report.contains("${kind.title} · Passed"))
        checks.select(CheckKind.Input)
        checks.gestures.run({ false }) { fail() }
        assertFalse(checks.report(35).contains("Passed"))
        checks.select(CheckKind.Local)
        assertEquals(report, checks.report(35))
    }

    @Test
    fun mixedOutcomesContinueWithTheOtherGroups() = runBlocking {
        val checks = DeviceChecks()
        for (failed in listOf(false, true)) {
            checks.runLocal { kind ->
                when {
                    kind == CheckKind.Sites ->
                        checks.sites.run({ it == Engine.Gecko }) { _, step ->
                            step(StorageProgress(StorageStep.Last, 162u))
                        }
                    kind == CheckKind.Forms && failed -> error("https://test.invalid/title")
                    else -> checks.completeLocalCheck(kind)
                }
            }
            assertEquals(
                if (failed) CheckStatus.Failed else CheckStatus.Unavailable,
                checks.local.status,
            )
            assertEquals(CheckStatus.Unavailable, checks.local.outcome(CheckKind.Sites))
            assertEquals(CheckStatus.Passed, checks.local.outcome(CheckKind.Input))
            assertFalse(checks.report(34).contains("https"))
        }
    }

    @Test
    fun stopDropsThePreviousReportAndSkipsTheRest() = runBlocking {
        val checks = DeviceChecks()
        checks.runLocal { checks.completeLocalCheck(it) }
        val started = CompletableDeferred<Unit>()
        val pending = launch {
            checks.runLocal { kind ->
                check(kind == localChecks.first())
                started.complete(Unit)
                awaitCancellation()
            }
        }
        started.await()
        assertThrows(IllegalStateException::class.java) { checks.report(35) }
        pending.cancelAndJoin()
        assertFalse(checks.running)
        assertTrue(checks.hasReport)
        assertEquals(CheckStatus.Stopped, checks.local.status)
        assertFalse(checks.report(35).contains("Passed"))
        checks.select(CheckKind.Input)
        assertFalse(checks.hasReport)
        checks.select(CheckKind.Local)
        checks.runLocal { checks.completeLocalCheck(it) }
        assertEquals(CheckStatus.Passed, checks.local.status)
    }

    @Test
    fun aPendingRestartAlwaysTakesPriority() = runBlocking {
        val checks = DeviceChecks(RestartPhase.Close)
        assertFalse(checks.canSelect(CheckKind.Local))
        checks.select(CheckKind.Local)
        checks.runLocal { fail() }
        assertEquals(CheckStatus.Idle, checks.local.status)
    }
}
