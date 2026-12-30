package app.mellownext.lab

import app.mellownext.core.*
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class SiteFlushRaceTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun aSecondWindowMustNotEraseAProfileTheFirstWindowStillShows() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val first = BrowserState(core, profiles = true)
            // BrowserProfiles.open returns the same Session to a new Activity.
            val second = BrowserState(core, profiles = true)
            try {
                val id = core.openUrl("", "https://lake.test").id
                core.perform(Action.TAB_ENGINE, id, "Chromium")
                first.observe()
                first.select(id)
                val page = requireNotNull(first.current)
                assertEquals(Engine.Chromium, page.engine)
                val live = requireNotNull(page.sites).webView
                second.clearSites()
                second.drain()
                var erasedLive = false
                second.removeRetiredSites { sites, _ ->
                    erasedLive = erasedLive || (page.alive && sites.webView == live)
                    false
                }
                assertFalse("Erased a profile that still has a live page", erasedLive)
                first.close()
                val removed = mutableListOf<String>()
                second.removeRetiredSites { old, _ ->
                    removed += old.webView
                    true
                }
                assertEquals(listOf(live), removed)
            } finally {
                second.close()
                first.close()
            }
        }
        Unit
    }
}
