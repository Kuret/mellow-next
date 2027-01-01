package app.mellownext.lab

import app.mellownext.core.FilterOutcome
import app.mellownext.core.Session
import java.net.HttpURLConnection
import java.net.Proxy
import java.net.URI
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class FilterRunnerTest {
    @get:Rule val folder = TemporaryFolder()

    // Run the HTTP server and Kotlin/Rust bindings. The separate device test uses GeckoView.
    @Test
    fun pageCountsRemainLocalToTheSelectedProfileAndVisit() = runBlocking {
        val records = StorageRecords(folder.newFolder())
        val tabs = mutableListOf<MobileTab>()
        val ids = mutableSetOf<String>()
        Session.open(folder.newFolder().path, null).use { session ->
            for (step in listOf(CheckedSpace.Shared, CheckedSpace.Isolated, null)) {
                val result =
                    filterVisit(session, Engine.Gecko, step == CheckedSpace.Isolated, records) {
                        tab,
                        id ->
                        tabs.add(tab)
                        assertTrue(ids.add(id))
                        assertEquals(step == CheckedSpace.Isolated, tab.privateContext != null)
                        assertEquals(FilterOutcome.WAITING, session.filterReport(id)?.scripts)
                        val source = URI(tab.url)
                        assertEquals("127.0.0.1", source.host)
                        fun get(path: String) {
                            val http =
                                source.resolve(path).toURL().openConnection(Proxy.NO_PROXY)
                                    as HttpURLConnection
                            try {
                                http.instanceFollowRedirects = false
                                http.connectTimeout = 3000
                                http.readTimeout = 3000
                                assertTrue(http.responseCode in 200..399)
                            } finally {
                                http.disconnect()
                            }
                        }
                        get(source.path)
                        get("/assets/$id/control.js")
                        get("/via/$id")
                        get("/worker-control/$id")
                        get("/worker-via/$id")
                        if (step == null) {
                            get("/assets/$id/ads/cbr.js")
                            get("/assets/$id/via/ads/cbr.js")
                            get("/ads/!rotator/$id/direct")
                            get("/ads/!rotator/$id/via")
                        }
                        get("/audit/$id/ready")
                        get("/audit/$id/worker-done")
                        get("/audit/$id/worker-result")
                        checkNotNull(session.filterReport(id))
                    }
                if (step != null)
                    assertEquals(CheckStatus.Passed, result.status(Engine.Gecko, step))
                else assertEquals(FilterOutcome.ALLOWED, result.scripts)
                assertFalse(tabs.last().alive)
            }
            assertEquals(3, ids.size)
            assertEquals(FilterOutcome.BLOCKED, session.filterReport(ids.first())?.worker)
            assertEquals(FilterOutcome.ALLOWED, session.filterReport(ids.last())?.worker)
            assertEquals(tabs.first().sites?.key, tabs.last().sites?.key)
            assertEquals(tabs.first().sites?.key, records.pending().single().second.key)
        }
    }

    @Test
    fun webViewUsesTwoDistinctNamedStoresAndCleansUpAfterAnInterruptedPage() = runBlocking {
        val records = StorageRecords(folder.newFolder())
        val profiles = mutableSetOf<String>()
        val tabs = mutableListOf<MobileTab>()
        val erased = mutableSetOf<String>()
        Session.open(folder.newFolder().path, null).use { session ->
            val failure = runCatching {
                records.use({ sites, webView ->
                    assertTrue(webView)
                    erased.add(sites.webView)
                }) {
                    for (isolated in listOf(false, true)) {
                        filterVisit(session, Engine.Chromium, isolated, records) { tab, id ->
                            tabs.add(tab)
                            assertEquals(Engine.Chromium, tab.engine)
                            assertNull(tab.privateContext)
                            assertEquals(isolated, tab.partition != null)
                            val profile = checkNotNull(tab.sites).webView
                            if (isolated) assertEquals(profile, tab.partition?.profile)
                            assertTrue(profiles.add(profile))
                            assertEquals(FilterOutcome.WAITING, session.filterReport(id)?.scripts)
                            if (isolated) throw FilterFailure(FilterIssue.Timeout)
                            checkNotNull(session.filterReport(id))
                        }
                    }
                }
            }
                .exceptionOrNull()
            assertEquals(FilterIssue.Timeout, (failure as? FilterFailure)?.issue)
        }
        assertEquals(2, profiles.size)
        assertTrue(tabs.none { it.alive })
        assertEquals(profiles, erased)
        assertTrue(records.pending().isEmpty())
    }
}
