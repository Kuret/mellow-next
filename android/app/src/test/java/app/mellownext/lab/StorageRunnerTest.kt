package app.mellownext.lab

import app.mellownext.core.Evidence
import org.junit.Assert.*
import org.junit.Test

class StorageRunnerTest {
    private fun sample() =
        Evidence(
            controls = 0u,
            directHits = 0u,
            redirectStarts = 0u,
            redirectHits = 0u,
            ready = 1u,
            clicks = 0u,
            leaks = 0u,
            video = 0u,
            keystrokes = 0u,
            stored = 1u,
            fresh = 1u,
            restored = 0u,
            reusedTab = 0u,
            reusedSession = 0u,
            storageDetails = "read=unreported",
            cosmetic = 0u,
            engineMajor = 162u,
        )

    @Test
    fun reloadRetainsTheMarkerAndTheTab() {
        val fresh = sample()
        val second = fresh.copy(restored = 1u, fresh = 0u)
        assertNull(fresh.problem(1u, false))
        assertNull(second.problem(1u, true))
        assertEquals(StorageIssue.NotFresh, second.problem(1u, false))
        assertEquals(StorageIssue.Missing, fresh.problem(1u, true))
        val reload = fresh.copy(ready = 2u, stored = 2u, restored = 1u, reusedTab = 1u)
        assertNull(reload.problem(2u, false))
        assertNull(reload.copy(restored = 2u, fresh = 0u).problem(2u, true))
        assertEquals(StorageIssue.Missing, reload.copy(restored = 0u).problem(2u, false))
    }

    @Test
    fun savedAndSessionCookiesHaveIndependentLifetimes() {
        val persistent = sample().copy(fresh = 0u, restored = 1u)
        assertNull(persistent.problem(1u, true, false))
        assertEquals(StorageIssue.LostCookie, persistent.problem(1u, true, true))
        val both = persistent.copy(reusedSession = 1u)
        assertNull(both.problem(1u, true, true))
        assertEquals(StorageIssue.OldCookie, both.problem(1u, true, false))
        val reload = both.copy(ready = 2u, stored = 2u, restored = 2u, reusedTab = 1u)
        assertNull(reload.problem(2u, true, false))
        assertEquals(StorageIssue.LostCookie, reload.problem(2u, true, true))
        assertNull(reload.copy(reusedSession = 2u).problem(2u, true, true))
        assertEquals(
            StorageIssue.OldCookie,
            reload.copy(reusedSession = 2u).problem(2u, true, false),
        )
        assertEquals(StorageIssue.Crossed, both.copy(leaks = 1u).problem(1u, true, false))
    }

    @Test
    fun aLeakTakesPriorityAndPartialEvidenceCannotPass() {
        val first = sample()
        assertEquals(
            StorageIssue.Crossed,
            first.copy(leaks = 1u, stored = 0u, ready = 0u).problem(1u, false),
        )
        assertEquals(StorageIssue.WrongTab, first.copy(reusedTab = 1u).problem(1u, false))
        assertEquals(StorageIssue.Unavailable, first.copy(stored = 0u).problem(1u, false))
        assertEquals(StorageIssue.Requests, first.copy(ready = 2u).problem(1u, false))
        assertEquals(StorageIssue.NotFresh, first.copy(fresh = 0u).problem(1u, false))
        assertEquals(StorageIssue.Missing, first.copy(fresh = 0u).problem(1u, true))
    }
}
