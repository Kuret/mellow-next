package app.mellownext.lab

import app.mellownext.core.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class MobileTabTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun aRedirectAloneCannotProveTheInitialMethod() {
        val nav = NavigationPolicy()
        val receipt = "https://one.test/receipt"
        nav.request(receipt, true, redirect = true)
        assertFalse(nav.canShare(receipt))
    }

    @Test
    fun anUnrelatedGetCannotAuthorizeARedirectedForm() {
        val nav = NavigationPolicy()
        nav.request("https://one.test/submit", false)
        nav.request("https://two.test/other", true)
        val receipt = "https://one.test/receipt"
        nav.request(receipt, true, redirect = true)
        assertFalse(nav.canShare(receipt))
    }

    @Test
    fun siteOriginOnlyAppearsAfterARealPageCommit() {
        Session.open(folder.newFolder().path, null).use { core ->
            core.openUrl("", "https://before.test/")
            val page = createPage(core)
            assertNull(page.activeOrigin)
            page.started()
            page.committed("https://BÜCHER.test:8443/private?q=secret", false)
            assertNull(page.activeOrigin)
            page.finished(true)
            assertEquals("https://xn--bcher-kva.test:8443", page.activeOrigin)
            page.started()
            assertNull(page.activeOrigin)
            page.committed("https://after.test/fail", true)
            page.finished(false)
            assertNull(page.activeOrigin)
            page.destroy()
        }
    }

    @Test
    fun mobileWritesUseTheDocumentThatWasActuallyDisplayed() {
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.openUrl("", "https://one.test")
            val page = createPage(core)
            val old = createPage(core)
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
    fun aPeerCanCloseAnEditorAfterItsUrlChangesWithoutLosingTheDraft() {
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.openUrl("", "https://one.test/new")
            val page = createPage(core)
            page.started()
            page.committed(start.url, true)
            page.named(start.url, "Journal")
            page.finished(true)
            page.userInput()
            for (url in
                listOf("https://one.test/draft?q=2", "https://one.test/draft#review", start.url)) {
                page.committed(url, true, sameDocument = true)
                page.finished(true)
                assertEquals(url, core.currentVisit(start.id)?.url)
                assertEquals(url, core.recent().first().url)
                assertEquals("Journal", core.sidebar().rows.single().title)
                assertTrue(page.edited && page.canReplace && !page.localResult)
            }
            core.closeTab(start.id)
            assertEquals(Change.PRESERVE, page.reconcile(core))
            page.recover()
            page.committed("https://one.test/still-here", true, sameDocument = true)
            page.finished(true)
            assertTrue(core.sidebar().rows.isEmpty())
            assertEquals(start.url, core.recent().first().url)
            assertTrue(page.edited)
            page.destroy()
        }
    }

    private fun createPage(core: Session): MobileTab {
        val row = core.sidebar().rows.single()
        return MobileTab(
            row,
            engineFor(row.requested),
            { tab, action -> tab.document.action(core) },
            { _, _ -> error("Unexpected popup") },
            sites = MobileSites(core.mobileSiteId()),
        )
    }

    @Test
    fun sameDocumentNeverGrantsPermissionToShare() {
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.openUrl("", "https://one.test/form")
            val page = createPage(core)
            page.started()
            page.committed("https://one.test/unproven", true, sameDocument = true)
            assertTrue(page.localResult)
            page.committed(start.url, false)
            page.userInput()
            page.committed("https://one.test/post", true, sameDocument = true)
            page.named(page.url, "Receipt")
            page.finished(true)
            assertTrue(page.edited && page.localResult && !page.canReplace)
            assertEquals(start, core.currentVisit(start.id))
            assertTrue(core.recent().isEmpty())
            page.started()
            page.committed("https://two.test/new", true)
            assertFalse(page.edited)
            page.userInput()
            page.committed("https://two.test:8443/not-this-site", true, sameDocument = true)
            assertTrue(page.edited && page.localResult)
            assertEquals("https://two.test/new", core.currentVisit(start.id)?.url)
            page.destroy()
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
