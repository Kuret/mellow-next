package app.mellownext.lab

import app.mellownext.core.*
import java.io.File
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class MobileSitesTest {
    @get:Rule val folder = TemporaryFolder()

    @Test(timeout = 30000)
    fun joiningSyncStartsSeparateStoresEvenWithTheSameAppDirectory() {
        val profiles = File(folder.root, "profiles")
        val app = folder.newFolder()
        val relay =
            ProcessBuilder(System.getProperty("mellow.lab"), "local", profiles.path, "2")
                .redirectError(ProcessBuilder.Redirect.INHERIT)
                .start()
        try {
            checkNotNull(relay.inputStream.bufferedReader().readLine())
            val storage = testStore()
            val key =
                Session.openBrowser(app.path, storage).use { local ->
                    val before = MobileSites(local.mobileSiteId())
                    val data = File(profiles, "peer-1.mellow.json").readBytes()
                    local.pairProfile(data).use { paired ->
                        val state = BrowserState(paired, profiles = true)
                        try {
                            val fresh = requireNotNull(state.sites)
                            assertNotEquals(before.webView, fresh.webView)
                            assertNotEquals(before.gecko, fresh.gecko)
                            val link = paired.openUrl("", "https://lake.test")
                            state.observe()
                            state.select(link.id)
                            assertSame(fresh, state.current?.sites)
                            assertNull(state.current?.privateContext)
                            paired.mobileSiteId()
                        } finally {
                            state.close()
                        }
                    }
                }
            Session.openBrowser(app.path, storage).use { again ->
                assertTrue(again.sidebar().paired)
                assertEquals(key, again.mobileSiteId())
            }
        } finally {
            relay.destroy()
            if (!relay.waitFor(2, TimeUnit.SECONDS)) relay.destroyForcibly().waitFor()
        }
    }

    @Test
    fun aDeviceWithoutNamedWebViewsFallsBackForOrdinaryTabsToo() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val state = BrowserState(core, profiles = false)
            try {
                state.open("https://lake.test")
                state.drain()
                state.requestEngine(state.selected, "Chromium")
                state.drain()
                assertEquals("Chromium", state.row!!.requested)
                assertEquals(Engine.Gecko, state.current?.engine)
                assertNull(state.current?.privateContext)
                assertNull(state.comparison(state.selected))
                assertFalse(state.canUseChromium)
            } finally {
                state.close()
            }
        }
        Unit
    }
}
