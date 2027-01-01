package app.mellownext.lab

import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import app.mellownext.core.LabException
import app.mellownext.core.Session
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowNetworkCapabilities

@RunWith(BrowserTestRunner::class)
@Config(sdk = [35])
class FiltersTest {
    @get:Rule val folder = TemporaryFolder()

    private val opened = mutableListOf<TestFilters>()

    private fun CoroutineScope.hub(fail: () -> Boolean = { false }) =
        Filters(
            this,
            { FilterFolders(folder.root, folder.root) },
            { _, _ -> if (fail()) error("damaged") else TestFilters().also { opened += it } },
            Dispatchers.Unconfined,
        )

    private fun sessions(count: Int, test: suspend CoroutineScope.(List<Session>) -> Unit) {
        val list = List(count) { Session.open(folder.newFolder().path, null) }
        try {
            runBlocking { test(list) }
        } finally {
            list.forEach { it.close() }
        }
    }

    @Test
    fun aLockedSpaceCanNeverAnswerAgain() =
        sessions(2) { (root, child) ->
            val hub = hub()
            val shared = hub.connect(root)
            val own = hub.connect(child)
            own.first { it is FilterState.Open }
            assertEquals(2, opened.size)
            assertSame(own, hub.connect(child))
            hub.disconnect(child)
            assertEquals(FilterState.Failed, own.value)
            yield()
            assertTrue(opened[1].closed)
            assertFalse(opened[0].closed)
            assertTrue(shared.value is FilterState.Open)
            assertNotSame(own, hub.connect(child))
        }

    @Test
    fun aSpaceThatLocksWhileItOpensLeavesNothingBehind() =
        sessions(1) { (root) ->
            val hub = hub()
            val state = hub.connect(root)
            hub.disconnect(root)
            coroutineContext.job.children.forEach { it.join() }
            assertEquals(FilterState.Failed, state.value)
            assertTrue(opened.all { it.closed })
        }

    @Test
    fun aFailedStartKeepsPagesClosedUntilAnotherTry() =
        sessions(1) { (root) ->
            var broken = true
            val hub = hub { broken }
            val state = hub.connect(root)
            state.first { it != FilterState.Opening }
            assertEquals(FilterState.Failed, state.value)
            broken = false
            assertTrue(hub.connect(root).first { it != FilterState.Opening } is FilterState.Open)
        }

    @Test
    fun theConnectionReachesTheListsAlsoWhenTheyOpenLater() =
        sessions(1) { (root) ->
            val hub = hub()
            hub.network(metered = true, online = true)
            hub.connect(root).first { it is FilterState.Open }
            assertEquals(true to true, opened.single().network)
            hub.network(metered = false, online = true)
            assertEquals(false to true, opened.single().network)
        }

    @Test
    fun aPreviewKeepsTheListsWhileTheSessionIsHidden() =
        sessions(1) { (root) ->
            var hidden = false
            val shared =
                object : TestFilters() {
                    override fun gecko(space: String) =
                        if (hidden) throw LabException.Locked("") else super.gecko(space)
                }
            shared.rules = "||marker.test^"
            val loose = LooseFilters(shared)
            assertTrue(loose.gecko("").overlay.contains("marker"))
            hidden = true
            val rules = loose.gecko("")
            assertEquals(shared.also { hidden = false }.gecko("").base, rules.base)
            assertFalse(rules.overlay.contains("marker"))
            assertTrue(JSONObject(rules.overlay).getBoolean("enabled"))
            loose.close()
            assertFalse(shared.closed)
        }

    @Test
    fun aMeteredConnectionIsReportedAndLeavingTheAppEndsDownloads() {
        val service =
            RuntimeEnvironment.getApplication().getSystemService(Context.CONNECTIVITY_SERVICE)
                as ConnectivityManager
        val seen = mutableListOf<Pair<Boolean, Boolean>>()
        val network = FilterNetwork { metered, online -> seen += metered to online }
        network.start(service)
        val callback = Shadows.shadowOf(service).networkCallbacks.single()
        val active = checkNotNull(service.activeNetwork)
        fun change(vararg capabilities: Int) {
            val found = ShadowNetworkCapabilities.newInstance()
            for (it in capabilities) Shadows.shadowOf(found).addCapability(it)
            callback.onCapabilitiesChanged(active, found)
        }
        val internet = NetworkCapabilities.NET_CAPABILITY_INTERNET
        change(internet)
        change(internet, NetworkCapabilities.NET_CAPABILITY_NOT_METERED)
        change(internet, NetworkCapabilities.NET_CAPABILITY_TEMPORARILY_NOT_METERED)
        callback.onLost(active)
        network.stop()
        assertEquals(
            listOf(true to true, false to true, false to true, true to false, true to false),
            seen,
        )
        assertTrue(Shadows.shadowOf(service).networkCallbacks.isEmpty())
        // A late answer of the system says nothing about the app that left.
        callback.onLost(active)
        assertEquals(5, seen.size)
    }
}
