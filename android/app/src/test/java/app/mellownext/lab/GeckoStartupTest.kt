package app.mellownext.lab

import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.snapshots.Snapshot
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test

class GeckoStartupTest {
    @Test
    fun aReadyEventAndExtensionListingCanRace() {
        assertEquals(GeckoProtection.Checking, geckoProtection(false, false, false, false))
        assertEquals(GeckoProtection.Checking, geckoProtection(false, false, true, true))
        assertEquals(GeckoProtection.Checking, geckoProtection(true, false, true, false))
        assertEquals(GeckoProtection.Ready, geckoProtection(true, false, true, true))
        assertEquals(GeckoProtection.Ready, geckoProtection(true, false, false, false))
        assertEquals(GeckoProtection.Unavailable, geckoProtection(true, true, false, false))
    }

    @Test
    fun onlyAReadySessionCanStartTheLatestNavigation() = runBlocking {
        val sent = mutableListOf<String>()
        val page = GeckoFirstLoad("first") { sent.add(it) }
        val state = mutableStateOf(GeckoProtection.Checking)
        val waiting =
            launch(start = CoroutineStart.UNDISPATCHED) {
                if (awaitGeckoProtection(1500) { state.value }) page.allow()
            }
        page.go("second")
        page.reload("first") { fail() }
        assertTrue(waiting.isActive && sent.isEmpty())
        Snapshot.withMutableSnapshot { state.value = GeckoProtection.Ready }
        waiting.join()
        assertEquals(listOf("second"), sent)
        page.allow()
        page.go("third")
        page.reload("first") { sent.add("refresh") }
        assertEquals(listOf("second", "third", "refresh"), sent)
    }

    @Test
    fun stoppingWhileExtensionsStartDoesNotFetchTheStoppedAddress() {
        val sent = mutableListOf<String>()
        val page = GeckoFirstLoad("first") { sent.add(it) }
        page.stop()
        page.allow()
        assertTrue(sent.isEmpty())
        page.reload("retry") { fail() }
        assertEquals(listOf("retry"), sent)
    }

    @Test
    fun timeoutFailureAndTabCloseNeverAllowALoad() = runBlocking {
        assertFalse(awaitGeckoProtection(25) { GeckoProtection.Checking })
        assertFalse(awaitGeckoProtection { GeckoProtection.Unavailable })
        val state = mutableStateOf(GeckoProtection.Checking)
        val pending =
            launch(start = CoroutineStart.UNDISPATCHED) {
                if (awaitGeckoProtection { state.value }) fail()
            }
        pending.cancelAndJoin()
        Snapshot.withMutableSnapshot { state.value = GeckoProtection.Ready }
        assertTrue(pending.isCancelled)
    }
}
