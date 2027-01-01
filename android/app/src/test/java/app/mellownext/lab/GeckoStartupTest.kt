package app.mellownext.lab

import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.*
import org.junit.Test

private class Addons(var present: Boolean, val stubborn: Int = 0) : GeckoAddons {
    val log = mutableListOf<String>()
    private var enabled = present

    override suspend fun runs(id: String): Boolean {
        assertEquals("uBlock0@raymondhill.net", id)
        return present && enabled
    }

    override suspend fun remove(id: String) {
        log += "remove"
        if (stubborn == 0) present = false else error("busy")
    }

    override suspend fun disable(id: String) {
        log += "disable"
        if (stubborn < 2) enabled = false
    }

    override suspend fun start() {
        assertFalse("Two blockers would run", present && enabled)
        log += "start"
    }
}

class GeckoStartupTest {
    @Test
    fun anOldInstallEndsUpWithOneBlocker() = runBlocking {
        val clean = Addons(false)
        assertTrue(startBlocker(clean))
        assertEquals(listOf("start"), clean.log)
        val old = Addons(true)
        assertTrue(startBlocker(old))
        assertEquals(listOf("remove", "start"), old.log)
        val busy = Addons(true, stubborn = 1)
        assertTrue(startBlocker(busy))
        assertEquals(listOf("remove", "disable", "start"), busy.log)
        // Neither worked. No page may load with both.
        val stuck = Addons(true, stubborn = 2)
        assertFalse(startBlocker(stuck))
        assertFalse("start" in stuck.log)
    }

    @Test
    fun onlyAReadySessionCanStartTheLatestNavigation() = runBlocking {
        val sent = mutableListOf<String>()
        val page = FirstLoad("first") { sent.add(it) }
        val state = MutableStateFlow(GeckoProtection.Checking)
        val waiting =
            launch(start = CoroutineStart.UNDISPATCHED) {
                if (awaitGeckoProtection(state, 1500) { state.value }) page.allow()
            }
        page.go("second")
        page.reload("first") { fail() }
        assertTrue(waiting.isActive && sent.isEmpty())
        state.value = GeckoProtection.Ready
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
        val page = FirstLoad("first") { sent.add(it) }
        page.stop()
        page.allow()
        assertTrue(sent.isEmpty())
        page.reload("retry") { fail() }
        assertEquals(listOf("retry"), sent)
    }

    @Test
    fun timeoutFailureAndTabCloseNeverAllowALoad() = runBlocking {
        val idle = MutableStateFlow(0)
        assertFalse(awaitGeckoProtection(idle, 25) { GeckoProtection.Checking })
        assertFalse(awaitGeckoProtection(idle) { GeckoProtection.Unavailable })
        val state = MutableStateFlow(GeckoProtection.Checking)
        val pending =
            launch(start = CoroutineStart.UNDISPATCHED) {
                if (awaitGeckoProtection(state) { state.value }) fail()
            }
        pending.cancelAndJoin()
        state.value = GeckoProtection.Ready
        assertTrue(pending.isCancelled)
    }
}
