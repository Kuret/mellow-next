package app.mellownext.lab

import app.mellownext.core.Session
import java.net.URI
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class RestartTrialTest {
    @get:Rule val folder = TemporaryFolder()

    @Test fun geckoKeepsOnlyTheSharedContext() = checkReopen(Engine.Gecko)

    @Test fun chromiumReopensAllFourStores() = checkReopen(Engine.Chromium)

    private fun checkReopen(engine: Engine) = runBlocking {
        val home = folder.newFolder()
        val known = mutableMapOf<String, String>()
        val routes = mutableSetOf<String>()
        val records = mutableSetOf<String>()
        val ports = mutableSetOf<Int>()

        suspend fun run(prior: RestartFixtures?): RestartFixtures {
            val steps = mutableListOf<StorageStep>()
            val result =
                Session.open(home.path, null).use { session ->
                    StorageTrial(
                            session,
                            engine,
                            erase = { _, _ -> error("no clear before restart") },
                            onVisit = { steps.add(it) },
                            record = { site, _ -> records.add(site.key) },
                        ) { tab, probe, restored ->
                            assertTrue(routes.add(probe.id))
                            val site = URI(probe.url)
                            assertEquals("127.0.0.1", site.host)
                            ports.add(site.port)
                            val key =
                                when (engine) {
                                    Engine.Chromium ->
                                        tab.partition?.profile ?: checkNotNull(tab.sites).webView
                                    Engine.Gecko ->
                                        tab.privateContext ?: checkNotNull(tab.sites).gecko
                                }
                            val token = "saved-${steps.last().slot}"
                            assertTrue(site.path.endsWith("/$token"))
                            val before = known.put(key, token)
                            if (restored) assertEquals(token, before) else assertNull(before)
                        }
                        .restart(prior)
                }
            assertEquals(restartVisits, steps)
            assertEquals(setOf(result.port.toInt()), ports)
            return result
        }
        val record = run(null)
        assertEquals(4, known.size)
        val ready = records.toSet()
        assertEquals(record, run(record))
        assertEquals(if (engine == Engine.Gecko) 7 else 4, known.size)
        assertEquals(10, routes.size)
        assertEquals(ready, records)
        assertEquals(if (engine == Engine.Gecko) 1 else 4, records.size)
    }
}
