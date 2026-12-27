package app.mellownext.lab

import app.mellownext.core.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class MobileTabTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun mobileWritesUseTheDocumentThatWasActuallyDisplayed() {
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.openUrl("", "https://one.test")
            val row = core.sidebar().rows.single()
            fun renderer() =
                MobileTab(
                    row,
                    engineFor(row.requested),
                    { tab, action -> tab.document.action(core) },
                    { _, _ -> error("Unexpected popup") },
                    sites = MobileSites(core.mobileSiteId()),
                )
            val page = renderer()
            val old = renderer()
            assertEquals(Engine.Gecko, page.engine)
            assertEquals(Engine.Chromium, engineFor("Chromium"))
            old.userInput()
            page.started()
            page.committed("https://two.test/confirm", false)
            page.named(page.url, "Private")
            page.finished(true)
            assertEquals(start, core.currentVisit(start.id))
            assertTrue(core.recent().isEmpty())
            page.committed("https://three.test/story", true)
            page.named(page.url, "New article")
            page.named("https://one.test", "Late title")
            page.finished(true)
            assertEquals("New article", core.recent().single().title)
            assertEquals(Change.UNCHANGED, page.reconcile(core))
            assertEquals(Change.PRESERVE, old.reconcile(core))
            old.recover()
            old.committed("https://stale.test", true)
            assertEquals(page.url, core.currentVisit(start.id)?.url)
            core.closeTab(start.id)
            assertEquals(Change.RETIRE, page.reconcile(core))
            page.destroy()
            old.destroy()
            page.finished(true)
            assertTrue(core.sidebar().rows.isEmpty())
        }
    }

    @Test
    fun redirectsAndUnknownMethodsCannotPromoteFormResults() {
        val nav = NavigationPolicy()
        assertFalse(nav.canShare("https://one.test"))
        nav.request("https://one.test", false)
        nav.request("https://two.test", true, true)
        assertFalse(nav.canShare("https://two.test"))
        nav.request("https://three.test/", true)
        assertTrue(nav.canShare("https://three.test/#one"))
        assertFalse(nav.canShare("https://three.test/?different"))
        nav.request("file:///data/secret", true)
        assertFalse(nav.canShare("file:///data/secret"))
    }
}
