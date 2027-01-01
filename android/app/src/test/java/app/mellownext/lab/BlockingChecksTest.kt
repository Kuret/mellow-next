package app.mellownext.lab

import app.mellownext.core.FilterOutcome.*
import app.mellownext.core.FilterReport
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test

class BlockingChecksTest {
    private val complete = FilterReport(BLOCKED, BLOCKED, false)

    @Test
    fun onlyAllEightBlockedRequestsPass() = runBlocking {
        val checks = BlockingChecks(Engine.Chromium)
        for (outcome in app.mellownext.core.FilterOutcome.entries) {
            for (store in CheckedSpace.entries) {
                for (worker in listOf(true, false)) {
                    checks.run({ true }) {
                        for (current in CheckedSpace.entries) {
                            measure(current) {
                                when {
                                    current != store -> complete
                                    worker -> complete.copy(worker = outcome)
                                    else -> complete.copy(scripts = outcome)
                                }
                            }
                        }
                    }
                    val expected =
                        when {
                            outcome == BLOCKED -> CheckStatus.Passed
                            worker && outcome == UNAVAILABLE -> CheckStatus.Unavailable
                            else -> CheckStatus.Failed
                        }
                    assertEquals(expected, checks.status)
                }
            }
        }
        checks.run({ false }) { fail() }
        assertEquals(CheckStatus.Unavailable, checks.status)
        assertTrue(checks.samples.isEmpty())
    }

    @Test
    fun cancellationAndMissingVisitsCannotLeaveASuccessfulReport() = runBlocking {
        val checks = DeviceChecks()
        checks.select(CheckKind.WebView)
        val job =
            launch(start = CoroutineStart.UNDISPATCHED) {
                checks.webView.run({ true }) {
                    measure(CheckedSpace.Shared) { complete }
                    measure(CheckedSpace.Isolated) { awaitCancellation() }
                }
            }
        assertTrue(checks.running)
        assertFalse(checks.hasReport)
        checks.select(CheckKind.Restart)
        assertEquals(CheckKind.WebView, checks.selected)
        job.cancelAndJoin()
        assertTrue(checks.hasReport)
        assertEquals(CheckStatus.Stopped, checks.webView.status)
        checks.webView.run({ true }) { measure(CheckedSpace.Shared) { complete } }
        assertEquals(CheckStatus.Failed, checks.webView.status)
        checks.webView.run({ true }) { error("https://example.test/unexpected") }
        val report = checks.report(35)
        assertFalse(report.contains("https"))
        assertFalse(report.contains("Passed"))
        checks.select(CheckKind.Gecko)
        assertFalse(checks.hasReport)
    }

    @Test
    fun aPrivateGeckoPageMayLackAServiceWorkerButNeverABlocker() {
        val found = complete.copy(worker = UNAVAILABLE)
        assertEquals(CheckStatus.Passed, found.status(Engine.Gecko, CheckedSpace.Isolated))
        assertEquals(CheckStatus.Unavailable, found.status(Engine.Gecko, CheckedSpace.Shared))
        assertEquals(CheckStatus.Unavailable, found.status(Engine.Chromium, CheckedSpace.Isolated))
        for (space in CheckedSpace.entries)
            assertEquals(
                CheckStatus.Failed,
                found.copy(scripts = ALLOWED).status(Engine.Gecko, space),
            )
    }
}
