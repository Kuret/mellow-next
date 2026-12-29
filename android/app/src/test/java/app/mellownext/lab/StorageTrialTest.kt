package app.mellownext.lab

import app.mellownext.core.Session
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class StorageTrialTest {
    @get:Rule val folder = TemporaryFolder()

    @Test fun geckoContextLifetimes() = checkAssignments(Engine.Gecko)

    @Test fun chromiumProfileLifetimes() = checkAssignments(Engine.Chromium)

    private fun checkAssignments(engine: Engine) = runBlocking {
        Session.open(folder.newFolder().path, null).use { session ->
            val known = mutableMapOf<String, String>()
            val visits = mutableSetOf<String>()
            val steps = mutableListOf<StorageStep>()
            val retired = mutableSetOf<String>()
            val cleanup = mutableSetOf<String>()
            StorageTrial(
                    session,
                    engine,
                    onVisit = { steps.add(it) },
                    record = { sites, owner ->
                        assertEquals(engine, owner)
                        cleanup.add(if (owner == Engine.Chromium) sites.webView else sites.gecko)
                    },
                    erase = { sites, _ ->
                        assertTrue(retired.add(sites.key))
                        true
                    },
                ) { tab, page, restored ->
                    assertTrue(visits.add(page.id))
                    assertEquals(visits.size, steps.size)
                    assertEquals(page.url, tab.url)
                    val sites = tab.sites
                    val partition = tab.partition
                    assertEquals(partition?.protectedSpace == true, sites == null)
                    assertFalse(sites?.key in retired)
                    val store =
                        when (engine) {
                            Engine.Gecko -> {
                                assertEquals(partition?.context, tab.privateContext)
                                tab.privateContext ?: checkNotNull(sites).gecko
                            }
                            Engine.Chromium -> {
                                assertNull(tab.privateContext)
                                partition?.let { checkNotNull(it.profile) }
                                    ?: checkNotNull(sites).webView
                            }
                        }
                    val marker = page.url.substringAfterLast("/")
                    val previous = known.put(store, marker)
                    assertEquals(restored, previous != null)
                    if (restored) assertEquals(previous, marker)
                }
                .run()
            assertEquals(16, visits.size)
            assertEquals(StorageStep.entries, steps)
            assertEquals(4, known.values.toSet().size)
            val persistent = known.keys.filterNot { it.startsWith("isolated-") }.toSet()
            assertEquals(persistent, cleanup)
            assertEquals(if (engine == Engine.Gecko) 2 else 7, cleanup.size)
            assertEquals(if (engine == Engine.Gecko) 2 else 3, retired.size)
        }
    }
}
