package app.mellownext.lab

import android.content.Context
import android.view.View
import app.mellownext.core.*
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class BrowserStateTest {
    @get:Rule val folder = TemporaryFolder()

    private class RecordingDriver : NativePage {
        var reloads = 0
        val loaded = mutableListOf<String>()
        var closed = false

        override fun attach(context: Context): View = error("unused")

        override fun release(view: View) = Unit

        override fun present(visible: Boolean, focused: Boolean) = Unit

        override fun go(url: String) {
            loaded += url
        }

        override fun stop() = Unit

        override fun reload() {
            reloads++
        }

        override fun back() = Unit

        override fun forward() = Unit

        override fun find(text: String, backward: Boolean) = Unit

        override fun close() {
            closed = true
        }
    }

    private fun runBrowser(test: suspend BrowserState.() -> Unit) {
        Session.open(folder.newFolder().path, null).use { core ->
            val state = BrowserState(core)
            try {
                runBlocking { state.test() }
            } finally {
                state.close()
            }
        }
    }

    private suspend fun BrowserState.preferGecko() {
        core.perform(Action.GLOBAL_ENGINE, "", "Gecko")
        observe()
    }

    @Test
    fun aNewTabUsesChromiumUntilTheUserChoosesAnotherDefault() = runBrowser {
        openTab("lake.test")
        assertEquals("Inherit", side.globalEngine)
        assertEquals("Inherit", row?.requested)
        assertEquals(Engine.Chromium, current?.engine)

        preferGecko()
        assertEquals(Engine.Chromium, current?.engine)
        openTab("ridge.test")
        assertEquals(Engine.Gecko, current?.engine)
        core.perform(Action.SPACE_ENGINE, side.spaceId, "Chromium")
        observe()
        openTab("creek.test")
        assertEquals(Engine.Chromium, current?.engine)
        val own = core.openUrl(side.spaceId, "https://meadow.test/").id
        core.perform(Action.TAB_ENGINE, own, "Gecko")
        observe()
        select(own)
        assertEquals(Engine.Gecko, current?.engine)

        // The fallback stays on this device. Clearing the choices brings it back.
        core.perform(Action.SPACE_ENGINE, side.spaceId, "Inherit")
        core.perform(Action.GLOBAL_ENGINE, "", "Inherit")
        observe()
        openTab("valley.test")
        assertEquals("Inherit", row?.requested)
        assertEquals(Engine.Chromium, current?.engine)
    }

    @Test
    fun aDeviceWithoutWebViewProfilesStillOpensNewTabsInGecko() {
        Session.open(folder.newFolder().path, null).use { core ->
            val state = BrowserState(core, profiles = false)
            try {
                runBlocking {
                    state.open("lake.test")
                    state.drain()
                }
                assertEquals(Engine.Gecko, state.platformEngine)
                assertEquals(Engine.Gecko, state.current?.engine)
                assertEquals("Inherit", state.side.globalEngine)
            } finally {
                state.close()
            }
        }
    }

    @Test
    fun aChangeInTheMiddleKeepsUnchangedRowsOnThePhone() = runBrowser {
        val ids = (1..9).map { core.openUrl(side.spaceId, "https://example.test/$it").id }
        observe()
        val initial = side
        core.perform(Action.RENAME, ids[4], "Middle")
        observe()
        assertSame(initial.rows.first(), side.rows.first())
        assertSame(initial.rows.last(), side.rows.last())
        assertNotSame(initial.rows[4], side.rows[4])
        assertEquals("Middle", side.rows[4].title)
        assertEquals(core.workspace(side.spaceId).rows, side.rows)
        core.relocate(ids[2], DropTarget.AFTER, ids[7])
        core.closeTab(ids[0])
        core.relocate(ids[4], DropTarget.ESSENTIALS, "")
        observe()
        val current = core.workspace(side.spaceId)
        assertEquals(current.rows, side.rows)
        assertSame(initial.rows[1], side.rows.first())
        assertEquals(current.essentials, side.essentials)
        assertTrue(tabs.isEmpty())
        // Skip a response. The next update must contain a complete list.
        core.workspacePatch(side.spaceId, side.cursor)
        core.closeTab(ids[6])
        observe()
        assertEquals(core.workspace(side.spaceId).rows, side.rows)
    }

    @Test
    fun newSubfolderExpandsItsAncestorsWithoutOpeningPages() = runBrowser {
        val root = core.perform(Action.NEW_FOLDER, "", "Trip")
        observe()
        collapse(root)
        createFolder(root, "Stops")
        drain()
        assertTrue(folded.isEmpty())
        assertEquals(root, side.rows.last().parentId)
        assertTrue(tabs.isEmpty())
        val nested = side.rows.last().id
        createFolder(nested, "Hotels")
        drain()
        assertEquals(2u, side.rows.last().depth)
        assertEquals(nested, side.rows.last().parentId)
    }

    @Test
    fun closingBeforeSubresourcesFinishKeepsOneVisitUnlessCleared() = runBrowser {
        suspend fun visit(clear: Boolean) {
            val tab = core.openUrl("", "https://walks.test/")
            observe()
            select(tab.id)
            val page = requireNotNull(current)
            page.committed(tab.url, true)
            drain()
            if (clear) core.clearHistory()
            closeTab(tab.id)
            drain()
            assertNull(core.currentVisit(tab.id))
        }
        visit(false)
        assertEquals("https://walks.test/", core.historyPage("", "", 10u).entries.single().url)
        visit(true)
        assertTrue(core.recent().isEmpty())
    }

    @Test
    fun pageLinksRespectTheSourceAndOnlyLoadOnSelection() = runBrowser {
        val tab = core.openUrl("", "https://walks.test/")
        observe()
        select(tab.id)
        val page = requireNotNull(current)
        page.lifecycle(true, true)
        page.committed(tab.url, true)
        page.finished(true)
        drain()
        assertTrue(page.links.offer("https://lake.test/"))
        assertFalse(page.links.offer("https://other.test/"))
        val chosen = checkNotNull(page.links.current)
        assertFalse(chosen.toString().contains("lake.test"))
        follow(chosen, background = true)
        follow(chosen, background = true)
        drain()
        assertEquals(tab.id, selected)
        assertEquals(listOf(tab.url, chosen.url), side.rows.map { it.url })
        assertNull(tabs[side.rows[1].id])
        assertTrue(page.links.offer("https://ridge.test/"))
        follow(checkNotNull(page.links.current), Engine.Chromium)
        drain()
        assertEquals("https://ridge.test/", current?.url)
        assertEquals(Engine.Chromium, current?.engine)
        assertEquals("Chromium", row?.tabEngine)
        assertSame(page, tabs[tab.id])
        assertEquals("Inherit", side.rows.first().tabEngine)
    }

    @Test
    fun pageLinksStayInTheEngineOfTheirPage() = runBrowser {
        val tab = core.openUrl("", "https://walks.test/")
        core.perform(Action.TAB_ENGINE, tab.id, "Gecko")
        observe()
        select(tab.id)
        suspend fun ready(): MobileTab {
            val page = requireNotNull(current)
            page.lifecycle(true, true)
            page.committed(page.url, true)
            page.finished(true)
            drain()
            return page
        }
        val page = ready()
        assertEquals(Engine.Gecko, page.engine)
        assertTrue(page.links.offer("https://lake.test/"))
        follow(checkNotNull(page.links.current))
        drain()
        assertEquals("https://lake.test/", current?.url)
        assertEquals(Engine.Gecko, current?.engine)
        assertEquals("Gecko", row?.tabEngine)
        // A page that opens a window gets the same engine for it.
        ready().openLink("https://ridge.test/")
        drain()
        assertEquals("https://ridge.test/", current?.url)
        assertEquals(Engine.Gecko, current?.engine)
        // The button for a new tab still uses the default.
        open("https://fresh.test/")
        drain()
        assertEquals("https://fresh.test/", current?.url)
        assertEquals(Engine.Chromium, current?.engine)
        assertEquals("Inherit", row?.tabEngine)
    }

    @Test
    fun lateImageHitsAndOldMenusDisappearWithTheirDocument() = runBrowser {
        val tab = core.openUrl("", "https://walks.test/")
        observe()
        select(tab.id)
        val page = requireNotNull(current)
        val links = page.links
        val target = "https://lake.test/"
        assertFalse(links.offer(target))
        page.lifecycle(true, true)
        page.committed(tab.url, true)
        page.finished(true)
        drain()
        for (raw in
            listOf(
                null,
                "file:///data",
                "javascript:alert(1)",
                "https://user@site.test/",
                "data:bad",
            )) assertFalse(links.offer(raw))
        val stale = checkNotNull(links.imageAnchor { fail("A late image tap was used") })
        page.committed("https://walks.test/#later", true, sameDocument = true)
        stale(target)
        val next = checkNotNull(links.imageAnchor { assertTrue(links.offer(it)) })
        next(target)
        next("https://other.test/")
        val address = checkNotNull(links.current)
        assertEquals(target, address.url)
        page.lifecycle(true, false)
        assertNull(links.current)
        page.lifecycle(true, true)
        assertTrue(links.offer(target))
        assertNull(takeLink(address))
        val fresh = checkNotNull(links.current)
        page.started()
        assertNull(links.current)
        follow(fresh)
        drain()
        assertEquals(1, side.rows.size)
        page.committed(page.url, true)
        page.finished(true)
        drain()
        assertTrue(links.offer(target))
        val before = checkNotNull(links.current)
        core.closeTab(tab.id)
        assertNull(takeLink(before))
        drain()
        assertTrue(side.rows.isEmpty())
    }

    @Test
    fun aPeerCloseDuringAPendingEditKeepsOnlyTheLiveLocalCopy() = runBrowser {
        val link = core.openUrl("", "https://sample.test")
        observe()
        select(link.id)
        val old = requireNotNull(current)
        old.committed(link.url, true)
        old.finished(true)
        drain()
        old.userInput()
        old.committed("https://sample.test/notes", true, sameDocument = true)
        core.closeTab(link.id)
        observe()
        assertTrue(old.alive && old.recovered && old.edited)
        assertSame(old, current)
        drain()
        assertTrue(core.sidebar().rows.isEmpty())
        assertEquals(link.url, core.recent().single().url)
        reopenAddress(recovered.single())
        drain()
        assertEquals("https://sample.test/notes", core.sidebar().rows.single().url)
    }

    @Test
    fun aPeerCloseDuringAPendingPostRevokesThePreviousGet() = runBrowser {
        val link = core.openUrl("", "https://sample.test")
        observe()
        select(link.id)
        val old = requireNotNull(current)
        old.committed(link.url, true)
        old.finished(true)
        drain()
        old.committed(link.url, false)
        core.closeTab(link.id)
        observe()
        drain()
        assertTrue(old.alive && old.recovered && old.localResult)
        assertTrue(
            runCatching { old.document.reopenAddress(core, side.spaceId, link.url) }.isFailure
        )
        assertTrue(core.sidebar().rows.isEmpty())
    }

    @Test
    fun aRemoteNavigationPreservesUnsavedInputInRecovered() = runBrowser {
        val link = core.openUrl("", "https://sample.test")
        observe()
        assertTrue(tabs.isEmpty())
        assertNull(current)
        assertEquals(link.id, side.rows.single().id)
        select(link.id)
        val old = requireNotNull(current)
        old.committed("https://sample.test/a", true)
        old.named(old.url, "Sample")
        old.finished(true)
        old.userInput()
        drain()
        assertEquals("Sample", side.rows.single().title)
        assertEquals(old.url, core.recent().single().url)
        val remote = core.currentVisit(link.id)!!
        core.navigate(link.id, remote.navigationId, "https://other.test/")
        observe()
        assertEquals("other.test", side.item(link.id)?.host)
        assertEquals(link.id, selected)
        assertSame(old, tabs[recovered.single()])
        assertTrue(old.recovered)
        old.named(old.url, "Detached title")
        assertNotSame(old, current)
        assertEquals("other.test", current?.host)
        core.closeTab(link.id)
        observe()
        assertNull(current)
        assertTrue(old.alive)
        assertTrue(side.rows.isEmpty())
        closeTab(recovered.single())
        assertEquals(Card.Close, sheet?.card)
        closeTab(recovered.single(), false)
        assertFalse(old.alive)
    }

    @Test
    fun aLivePageFollowsWithoutPublishingTheReceiversRedirects() = runBrowser {
        val link = core.openUrl(side.spaceId, "https://sample.test/a")
        observe()
        select(link.id)
        val old = requireNotNull(current)
        old.committed(old.url, true)
        old.finished(true)
        drain()
        core.navigate(link.id, core.currentVisit(link.id)!!.navigationId, "https://other.test/")
        observe()
        assertEquals(link.id, selected)
        assertNull(previousPage(link.id))
        assertTrue(recovered.isEmpty())
        assertFalse(old.alive)
        val fresh = requireNotNull(current)
        assertEquals("other.test", fresh.host)
        fresh.committed("https://m.other.test/", true)
        fresh.named(fresh.url, "Phone")
        fresh.finished(true)
        drain()
        assertEquals("https://other.test/", core.currentVisit(link.id)?.url)
        fresh.localAction()
        fresh.committed("https://m.other.test/next", true, sameDocument = true)
        drain()
        assertEquals("https://m.other.test/next", core.currentVisit(link.id)?.url)
    }

    @Test
    fun aPeerCannotStartABackgroundPage() = runBrowser {
        val link = core.openUrl(side.spaceId, "https://sample.test/a")
        observe()
        select(link.id)
        val page = requireNotNull(current)
        page.committed(page.url, true)
        page.finished(true)
        drain()
        val second = core.openUrl(side.spaceId, "https://example.test/")
        observe()
        select(second.id)
        val active = requireNotNull(current)
        core.navigate(link.id, core.currentVisit(link.id)!!.navigationId, "https://other.test/")
        observe()
        assertSame(active, current)
        assertFalse(page.alive)
        assertNull(tabs[link.id])
        select(link.id)
        assertEquals("other.test", current?.host)
    }

    @Test
    fun aParkedDraftCannotLeakToAnotherSpaceOrBeReopenedAfterAPost() = runBrowser {
        val first = side.spaceId
        val second = core.createSpace("Reading")
        val link = core.openUrl(first, "https://sample.test")
        observe()
        select(link.id)
        val old = requireNotNull(current)
        old.committed(link.url, true)
        old.finished(true)
        old.userInput()
        drain()
        changeSpace(second)
        core.closeTab(link.id)
        drain()
        assertTrue(recovered.isEmpty())
        val copy = recoveredIn(first).single()
        select(copy)
        reopenAddress(copy)
        drain()
        assertNull(current)
        assertTrue(side.rows.isEmpty())
        changeSpace(first)
        assertEquals(copy, selected)
        assertSame(old, current)
        assertTrue(old.alive && old.recovered)
        old.committed(link.url, false)
        old.finished(true)
        reopenAddress(copy)
        drain()
        assertTrue(side.rows.isEmpty())
        old.committed(link.url, true)
        old.finished(true)
        reopenAddress(copy)
        drain()
        assertEquals(link.url, side.rows.single().url)
        assertNotEquals(link.id, selected)
        assertNotEquals(copy, selected)
        assertSame(old, tabs[copy])
        assertTrue(old.edited)
        assertTrue(core.workspace(second).rows.isEmpty())
    }

    @Test
    fun keepTransfersOnlyTheConfirmedAddressToOneFolder() = runBrowser {
        val home = side.spaceId
        val space = core.createSpace("Reading")
        val folder = core.perform(Action.NEW_FOLDER, space, "Weekend")
        observe()
        keep("javascript:malicious()", space, folder)
        keep("https://test.example/path", home, folder)
        drain()
        assertTrue(side.rows.isEmpty())
        assertNull(current)
        assertTrue(core.recent().isEmpty())
        keep("https://test.example/path", space, folder)
        drain()
        assertEquals(space, side.spaceId)
        assertEquals(folder, row?.parentId)
        assertEquals("test.example", current?.host)
        assertTrue(core.workspace(home).rows.isEmpty())
        assertTrue(core.recent().isEmpty())
    }

    @Test
    fun comparingPreservesTheOriginalFormAndKeepsPostResultsOutOfTheGrid() = runBrowser {
        preferGecko()
        wide = true
        open("lake.test")
        drain()
        val a = selected
        val original = requireNotNull(current)
        original.committed(original.url, true)
        original.userInput()
        drain()
        assertEquals(Engine.Chromium, comparison(a))
        compare(a)
        drain()
        val b = selected
        assertNotEquals(a, b)
        assertSame(original, tabs[a])
        assertTrue(original.edited)
        assertEquals(Engine.Chromium, current?.engine)
        assertEquals(original.url, current?.url)
        assertEquals(listOf(a, b), panes)
        wide = false
        assertEquals(listOf(b), panes)
        select(a)
        original.committed("https://lake.test/result", false)
        drain()
        assertNull(comparison(a))
        compare(a)
        drain()
        assertEquals(2, side.rows.size)
        assertEquals("https://lake.test/", side.item(a)?.url)
    }

    @Test
    fun newDefaultsAndPeerEngineChangesNeverReplaceMyLiveSession() = runBrowser {
        preferGecko()
        open("lake.test")
        drain()
        val id = selected
        val live = requireNotNull(current)
        live.userInput()
        core.perform(Action.GLOBAL_ENGINE, "", "Chromium")
        observe()
        select(id)
        assertSame(live, current)
        core.perform(Action.TAB_ENGINE, id, "Chromium")
        observe()
        home()
        select(id)
        assertSame(live, current)
        assertTrue(recovered.isEmpty())
        open("ridge.test")
        drain()
        assertEquals(Engine.Chromium, current?.engine)
    }

    @Test
    fun reloadFollowsTheSpaceDefaultOnlyAfterProtectingMyWork() = runBrowser {
        preferGecko()
        open("lake.test")
        drain()
        val id = selected
        val old = requireNotNull(current)
        old.userInput()
        drain()
        core.perform(Action.SPACE_ENGINE, side.spaceId, "Chromium")
        observe()
        assertSame(old, current)
        assertNull(replacement)
        reload()
        assertEquals(Card.ConfirmEngine, sheet?.card)
        dismiss()
        drain()
        assertSame(old, current)
        assertNull(replacement)
        reload()
        applyEngine(requireNotNull(sheet?.switch))
        drain()
        val next = requireNotNull(replacement)
        assertEquals(Engine.Chromium, next.engine)
        assertEquals(old.url, next.url)
        next.committed(next.url, true)
        next.finished(true)
        settleSwitch(next)
        drain()
        assertSame(next, current)
        assertEquals(id, selected)
        assertEquals("Inherit", row?.tabEngine)
        assertSame(old, tabs[recovered.single()])
    }

    @Test
    fun typedAddressUsesTheNewDefaultAndOnlyCommitsAfterTheCandidateLoads() = runBrowser {
        preferGecko()
        open("lake.test")
        drain()
        val old = requireNotNull(current)
        val id = selected
        core.perform(Action.GLOBAL_ENGINE, "", "Chromium")
        observe()
        open("ridge.test/trail", id)
        drain()
        val next = requireNotNull(replacement)
        assertEquals("https://ridge.test/trail", next.url)
        assertEquals("ridge.test", next.title)
        assertEquals(Engine.Chromium, next.engine)
        assertSame(old, current)
        assertEquals("lake.test", row?.host)
        next.committed(next.url, true)
        next.finished(true)
        settleSwitch(next)
        drain()
        assertSame(next, current)
        assertEquals(id, selected)
        assertFalse(old.alive)
        assertEquals("ridge.test", row?.host)
        assertEquals("Inherit", row?.tabEngine)
    }

    @Test
    fun staleEngineConfirmationCannotLoadOrChangeTheNewDocument() = runBrowser {
        preferGecko()
        open("lake.test")
        drain()
        val old = requireNotNull(current)
        val id = selected
        old.userInput()
        drain()
        requestEngine(id, "Chromium")
        val request = requireNotNull(sheet?.switch)
        assertEquals("Inherit", row?.tabEngine)
        core.navigate(id, requireNotNull(row).navigationId, "https://other.test/")
        applyEngine(request)
        drain()
        assertNull(replacement)
        assertSame(old, tabs[recovered.single()])
        assertEquals("Inherit", side.item(id)?.tabEngine)
        assertEquals("other.test", side.item(id)?.host)
        assertEquals("Your edits are in Recovered on this device.", message)
    }

    @Test
    fun aPeerEnginePreferenceArrivingWithTheFirstPaintKeepsTheOriginalTab() = runBrowser {
        preferGecko()
        val id = openTab("meadow.test")
        val starting = requireNotNull(current)
        starting.driver = RecordingDriver()
        starting.committed(starting.url, true)
        starting.finished(true)
        requestEngine(id, "Chromium")
        drain()
        val candidate = requireNotNull(replacement)
        candidate.started()
        candidate.committed("https://redirect.test/", true)
        candidate.finished(true)
        assertTrue(candidate.canReplace)

        // The sidebar hasn't drawn the peer's new preference yet.
        core.perform(Action.TAB_ENGINE, id, "WebKit")
        settleSwitch(candidate)
        drain()
        assertSame(starting, current)
        assertFalse(candidate.alive)
        assertNull(replacement)
        assertEquals("WebKit", row?.requested)
        assertEquals("meadow.test", row?.host)
        assertEquals("This tab changed elsewhere. Choose the engine again.", message)
    }

    @Test
    fun aSpaceMoveAtFirstPaintRechecksTheDestinationEngine() = runBrowser {
        preferGecko()
        val home = side.spaceId
        val other = core.createSpace("Other")
        val id = openTab("meadow.test")
        core.perform(Action.SPACE_ENGINE, home, "Chromium")
        core.perform(Action.SPACE_ENGINE, other, "Gecko")
        observe()
        val old = requireNotNull(current)
        old.driver = RecordingDriver()
        old.committed(old.url, true)
        old.finished(true)
        reload()
        drain()
        val candidate = requireNotNull(replacement)
        assertEquals(Engine.Chromium, candidate.engine)
        candidate.started()
        candidate.committed(candidate.url, true)
        candidate.finished(true)
        assertTrue(candidate.canReplace)

        // The sidebar still shows the source Space when the candidate completes.
        core.relocate(id, DropTarget.SPACE, other)
        settleSwitch(candidate)
        drain()
        assertFalse(candidate.alive)
        assertNull(replacement)
        assertSame(old, current)
        assertEquals(other, side.spaceId)
        assertEquals("Gecko", row?.requested)
    }

    @Test
    fun pendingDefaultSwitchIsCancelledIfTheRequestedEngineChangesAgain() = runBrowser {
        preferGecko()
        open("lake.test")
        drain()
        val old = requireNotNull(current)
        core.perform(Action.GLOBAL_ENGINE, "", "Chromium")
        observe()
        open("ridge.test", selected)
        drain()
        val next = requireNotNull(replacement)
        core.perform(Action.GLOBAL_ENGINE, "", "Gecko")
        observe()
        assertFalse(next.alive)
        assertNull(replacement)
        assertSame(old, current)
        assertEquals("lake.test", row?.host)
        assertTrue(core.recent().isEmpty())
    }

    @Test
    fun pickingMixedEnginesAndFoldingCannotRewriteTheSplit() = runBrowser {
        preferGecko()
        wide = true
        open("one.test")
        drain()
        val a = selected
        open("two.test")
        drain()
        val b = selected
        action(Action.TAB_ENGINE, b, "Chromium")
        drain()
        split(a, b)
        drain()
        assertEquals(listOf(a, b), panes)
        assertEquals(Engine.Gecko, current?.engine)
        focus(b)
        assertEquals(Engine.Chromium, current?.engine)
        val original = core.layout(b)
        wide = false
        assertEquals(listOf(b), panes)
        select(a)
        assertEquals(listOf(a), panes)
        wide = true
        assertEquals(original, core.layout(a))
        closeTab(a)
        drain()
        assertEquals(b, selected)
        assertNull(layout)
        restore()
        drain()
        assertNotEquals(a, selected)
        assertEquals("one.test", row?.host)
    }

    @Test
    fun activeSpaceFoldersAndEssentialsFollowTheirOwnVisibilityRules() = runBrowser {
        val home = side.spaceId
        open("https://one.test")
        drain()
        val tab = selected
        action(Action.NEW_FOLDER, home, "Ideas")
        drain()
        val folder = side.rows.last().id
        mutate { relocate(tab, DropTarget.INSIDE, folder) }
        drain()
        collapse(folder)
        assertEquals("Ideas", side.visibleRows(folded).single().title)
        collapse(folder)
        assertEquals(tab, side.visibleRows(folded).last().id)
        mutate { relocate(tab, DropTarget.ESSENTIALS, "") }
        createSpace("Travel")
        drain()
        assertEquals("Travel", side.spaceName)
        assertEquals("one.test", side.essentials.single().host)
        assertEquals("", selected)
        open("A new destination")
        drain()
        assertTrue(row?.url?.contains("duckduckgo.com") == true)
        changeSpace(home)
        assertEquals(tab, selected)
        assertEquals("Ideas", side.rows.single().title)
    }

    @Test
    fun failedPrivateOrCancelledCandidateCannotReplaceAnEditedPage() = runBrowser {
        preferGecko()
        open("editor.test")
        drain()
        val old = requireNotNull(current)
        val tab = selected
        old.userInput()
        for (case in listOf("private", "failed", "cancelled", "timeout")) {
            action(Action.TAB_ENGINE, tab, "Chromium")
            drain()
            val next = requireNotNull(replacement)
            next.started()
            when (case) {
                "private" -> {
                    next.committed("https://secret.test/post", false)
                    next.finished(true)
                }
                "failed" -> {
                    next.committed("https://failed.test", true)
                    next.named(next.url, "Failed")
                    next.finished(false)
                }
                "cancelled" -> {
                    next.committed("https://other.test", true)
                    next.finished(true)
                    assertTrue(back())
                }
            }
            settleSwitch(next)
            drain()
            assertFalse(next.alive)
            assertSame(old, current)
            assertTrue(old.alive && old.edited)
            assertEquals("editor.test", row?.host)
            assertNull(replacement)
            assertTrue(recovered.isEmpty())
            assertTrue(core.recent().isEmpty())
        }
    }

    @Test
    fun aPeerNavigationDuringEngineStartupWinsWithoutLosingADraft() = runBrowser {
        preferGecko()
        open("editor.test")
        drain()
        val old = requireNotNull(current)
        old.userInput()
        action(Action.TAB_ENGINE, selected, "Chromium")
        drain()
        val next = requireNotNull(replacement)
        next.committed("https://candidate.test", true)
        next.finished(true)
        val pending = requireNotNull(row)
        core.navigate(pending.id, pending.navigationId, "https://peer.test/")
        settleSwitch(next)
        drain()
        assertSame(old, tabs[recovered.single()])
        assertTrue(old.alive && old.recovered)
        assertEquals("peer.test", current?.host)
        assertNull(replacement)
        assertFalse(next.alive)
        assertEquals("peer.test", side.rows.single().host)
        assertTrue(core.recent().isEmpty())
    }

    @Test
    fun engineSwitchKeepsInputAndLateCallbacksCannotOverwriteTheReplacement() = runBrowser {
        preferGecko()
        open("editor.test")
        drain()
        val old = requireNotNull(current)
        val tab = selected
        old.userInput()
        action(Action.TAB_ENGINE, tab, "Chromium")
        drain()
        val next = requireNotNull(replacement)
        next.committed(next.url, true)
        next.named(next.url, "Editor")
        next.finished(true)
        assertSame(old, current)
        assertTrue(core.recent().isEmpty())
        settleSwitch(next)
        drain()
        assertTrue(replacement == null)
        assertSame(next, current)
        assertEquals("Editor", core.recent().single().title)
        assertEquals(tab, selected)
        assertEquals(Engine.Chromium, current?.engine)
        assertEquals(old, tabs[recovered.single()])
        assertTrue(old.recovered)
        old.committed("https://never.test", true)
        drain()
        assertEquals("editor.test", row?.host)
    }

    private suspend fun BrowserState.openTab(address: String): String {
        open(address)
        drain()
        return selected
    }

    @Test
    fun aPeerCloseOfTheSelectedPaneLeavesItsVisibleNeighbourSelected() = runBrowser {
        wide = true
        val a = openTab("one.test")
        val b = openTab("two.test")
        split(a, b)
        drain()
        assertEquals(a, selected)
        assertEquals(listOf(a, b), panes)
        val kept = requireNotNull(tabs[b])
        kept.committed(kept.url, true)
        kept.finished(true)
        drain()
        kept.userInput()
        val visit = core.currentVisit(b)
        core.closeTab(a)
        observe()
        assertEquals(b, selected)
        assertEquals(listOf(b), panes)
        assertNull(layout)
        assertSame(kept, current)
        assertTrue(kept.alive && kept.edited && !kept.recovered)
        assertTrue(recovered.isEmpty())
        assertNull(tabs[a])
        drain()
        assertSame(kept, tabs[b])
        assertEquals(visit, core.currentVisit(b))
        assertEquals(b, core.preferences().selectedTab)

        // In a larger grid the neighbour keeps the focus, in the grid as it is now.
        val c = openTab("three.test")
        val d = openTab("four.test")
        val e = openTab("five.test")
        split(c, d)
        drain()
        core.splitTabs(d, e, true)
        observe()
        assertEquals(listOf(c, d, e), panes)
        val neighbour = requireNotNull(tabs[d])
        core.closeTab(c)
        observe()
        assertEquals(d, selected)
        assertSame(neighbour, current)
        assertEquals(core.layout(d), layout)
    }

    @Test
    fun retryingAddressAfterAPeerClosesItsPaneOpensOneFreshTab() = runBrowser {
        val space = side.spaceId
        wide = true
        val target = openTab("first.test")
        val sibling = openTab("second.test")
        split(target, sibling)
        drain()
        assertEquals(target, selected)
        assertEquals(listOf(target, sibling), panes)

        val kept = requireNotNull(tabs[sibling])
        kept.committed(kept.url, true)
        kept.finished(true)
        kept.userInput()
        drain()
        val driver = RecordingDriver()
        kept.driver = driver
        val siblingVisit = requireNotNull(core.currentVisit(sibling))

        fun submit(url: String) {
            val editor = requireNotNull(sheet)
            assertEquals(Card.Address, editor.card)
            assertEquals(target, editor.id)
            suggestions(editor, url, emptyList()).single { it.key.startsWith("address:") }.click()
        }

        fun assertSiblingUnchanged() {
            assertSame(kept, tabs[sibling])
            assertTrue(kept.alive && kept.edited && !kept.recovered)
            assertEquals(siblingVisit, core.currentVisit(sibling))
            assertEquals(siblingVisit.url, kept.url)
            assertTrue(driver.loaded.isEmpty())
            assertFalse(driver.closed)
        }

        val attempted = "https://older.test/"
        show(Card.Address)
        submit(attempted)
        // The target has no driver. Its save runs only when we drain the writer.
        core.closeTab(target)
        drain()

        assertEquals(sibling, selected)
        assertEquals(listOf(sibling), panes)
        assertSame(kept, current)
        assertEquals(sibling, core.workspace(space).rows.single().id)
        assertNull(core.currentVisit(target))
        assertEquals(attempted, sheet?.hint)
        assertNotNull(message)
        assertSiblingUnchanged()

        val retry = "https://retry.test/"
        submit(retry)
        drain()

        assertNull(sheet)
        assertEquals(space, side.spaceId)
        val fresh = core.workspace(space).rows.single { it.id != sibling }
        assertEquals(fresh.id, selected)
        assertEquals(retry, fresh.url)
        assertNull(core.currentVisit(target))
        assertSiblingUnchanged()
    }

    @Test
    fun aRecoveredDraftOutranksTheNeighbourOfAClosedPane() = runBrowser {
        wide = true
        val a = openTab("one.test")
        val b = openTab("two.test")
        split(a, b)
        drain()
        val draft = requireNotNull(current)
        draft.committed(draft.url, true)
        draft.finished(true)
        drain()
        draft.userInput()
        core.closeTab(a)
        observe()
        assertSame(draft, current)
        assertEquals(recovered.single(), selected)
        assertTrue(draft.alive && draft.recovered && draft.edited)
        assertNotNull(tabs[b])
    }

    @Test
    fun aPeerCloseNeverSelectsAHiddenPane() = runBrowser {
        // A phone shows one pane. Closing it still leads to the start page.
        val a = openTab("one.test")
        val b = openTab("two.test")
        split(a, b)
        drain()
        assertEquals(listOf(a), panes)
        core.closeTab(a)
        observe()
        assertEquals("", selected)
        assertNotNull(tabs[b])

        // Both visible panes close. The third pane was hidden and stays unselected.
        wide = true
        short = true
        val c = openTab("three.test")
        val d = openTab("four.test")
        val e = openTab("five.test")
        split(c, d)
        drain()
        core.splitTabs(d, e, true)
        observe()
        assertEquals(listOf(c, d), panes)
        core.closeTab(c)
        core.closeTab(d)
        observe()
        assertEquals("", selected)
        assertNotNull(side.item(e))

        // Moving the focused tab out of the split leaves its live page selected.
        val home = side.spaceId
        val f = openTab("six.test")
        val g = openTab("seven.test")
        split(f, g)
        drain()
        assertEquals(listOf(f, g), panes)
        val elsewhere = core.createSpace("Elsewhere")
        val kept = requireNotNull(tabs[f])
        core.relocate(f, DropTarget.SPACE, elsewhere)
        observe()
        assertEquals(f, selected)
        assertSame(kept, current)
        assertEquals(elsewhere, side.spaceId)
        assertNull(layout)
        assertNull(side.item(g))
        changeSpace(home)
        assertNotNull(side.item(g))

        // A close made on this device keeps its own companion rule.
        split(b, g)
        drain()
        assertEquals(listOf(b, g), panes)
        closeTab(b)
        drain()
        assertEquals(g, selected)
    }

    @Test
    fun aLiveEssentialFollowsItsNewSpaceWithoutReloadingOrLosingADraft() = runBrowser {
        val home = side.spaceId
        val elsewhere = core.createSpace("Elsewhere")
        val tab = openTab("map.test")
        val page = requireNotNull(current)
        page.committed(page.url, true)
        page.finished(true)
        drain()
        core.relocate(tab, DropTarget.ESSENTIALS, "")
        observe()
        changeSpace(elsewhere)
        select(tab)
        drain()
        page.userInput()
        assertSame(page, current)
        assertEquals(elsewhere, side.spaceId)
        core.relocate(tab, DropTarget.SPACE, home)
        observe()
        assertEquals(home, side.spaceId)
        assertEquals(tab, selected)
        assertSame(page, current)
        assertTrue(page.edited && page.alive && !page.recovered)
        drain()
        assertEquals(home, core.preferences().spaceId)
        assertEquals(tab, core.preferences().selectedTab)

        // A background move must leave the page in front alone.
        val next = openTab("guide.test")
        core.relocate(tab, DropTarget.SPACE, elsewhere)
        observe()
        assertEquals(home, side.spaceId)
        assertEquals(next, selected)
        assertNull(side.item(tab))
    }

    @Test
    fun anEssentialRestoredByASpaceChangeRecoversWhereItWasLastVisible() = runBrowser {
        val first = side.spaceId
        val second = core.createSpace("Reading")
        val tab = openTab("map.test")
        core.relocate(tab, DropTarget.ESSENTIALS, "")
        observe()
        select(tab)
        val page = requireNotNull(current)
        val driver = RecordingDriver()
        page.driver = driver
        page.committed(page.url, true)
        page.finished(true)
        drain()
        changeSpace(second)
        select(tab)
        assertSame(page, current)

        // The first Space shows its remembered selection without a new select().
        changeSpace(first)
        assertEquals(tab, selected)
        assertSame(page, current)
        page.userInput()
        drain()
        core.closeTab(tab)
        observe()
        val copy = recoveredIn(first).single()
        assertTrue(recoveredIn(second).isEmpty())
        assertEquals(copy, selected)
        assertSame(page, current)
        assertTrue(page.alive && page.edited && page.recovered)
        assertFalse(driver.closed)
        assertEquals(0, driver.reloads)
        assertTrue(driver.loaded.isEmpty())

        // The other Space forgets the closed tab. The draft waits in the first.
        changeSpace(second)
        assertNull(current)
        changeSpace(first)
        assertEquals(copy, selected)
        assertSame(page, current)
    }

    @Test
    fun anUnfoldedScreenShowsAndFocusesEveryPane() = runBrowser {
        wide = true
        val a = openTab("one.test")
        val b = openTab("two.test")
        val c = openTab("three.test")
        val d = openTab("four.test")
        split(a, b)
        drain()
        core.splitTabs(b, c, true)
        core.splitTabs(a, d, true)
        observe()
        // (a / d) | (b / c)
        val all = listOf(a, d, b, c)
        select(a)
        assertEquals(all, panes)
        assertTrue(all.all { it in tabs })
        val grid = layout
        val pages = all.map { tabs[it] }
        for (id in all) {
            focus(id)
            assertEquals(id, selected)
            assertEquals(all, panes)
            assertEquals(grid?.revision, layout?.revision)
            assertTrue(id in requireNotNull(layout).pair.tabs)
        }
        assertEquals(pages, all.map { tabs[it] })
        // On a phone held sideways the last focused pane keeps its own neighbor.
        short = true
        assertEquals(listOf(b, c), panes)
        wide = false
        assertEquals(listOf(c), panes)
        wide = true
        short = false

        // The focus stays inside the pair when a peer closes the focused pane.
        core.closeTab(c)
        observe()
        assertEquals(b, selected)
        assertEquals(listOf(a, d, b), panes)
        core.closeTab(b)
        observe()
        assertEquals(a, selected)
        assertEquals(listOf(a, d), panes)
        assertSame(pages[0], current)
    }

    @Test
    fun aPeerResizeKeepsTheFocusedPairOfANestedSplit() = runBrowser {
        fun resize(tab: String, index: Int, percent: Int, stacked: Boolean) {
            val grid = requireNotNull(core.layout(tab))
            core.setDivider(
                grid.gridId,
                grid.revision,
                grid.dividers[index].id,
                percent.toUByte(),
                stacked,
            )
            observe()
        }
        wide = true
        short = true
        val a = openTab("one.test")
        val b = openTab("two.test")
        val c = openTab("three.test")
        split(a, b)
        drain()
        core.splitTabs(b, c, true)
        observe()
        // a | (b / c), with the focus moved from a to b.
        select(a)
        assertEquals(listOf(a, b), panes)
        focus(b)
        val left = requireNotNull(tabs[a])
        val right = requireNotNull(current)
        resize(b, 0, 30, false)
        assertEquals(listOf(a, b), panes)
        assertEquals(b, selected)
        assertEquals(core.layout(a), layout)
        assertEquals(30, layout?.dividers?.first()?.firstPercent?.toInt())
        resize(b, 0, 30, true)
        assertEquals(listOf(a, b), panes)
        assertTrue(layout?.pair?.vertical == true)
        resize(b, 1, 70, true)
        assertEquals(listOf(a, b), panes)
        assertEquals(core.layout(b)?.revision, layout?.revision)
        assertSame(left, tabs[a])
        assertSame(right, current)

        // A swap of the two visible panes shows them in their new order.
        core.perform(Action.SWAP, a, "")
        observe()
        assertEquals(listOf(b, a), panes)
        assertEquals(b, selected)
        // Selecting a tab in the sidebar asks for that tab's own pair.
        select(a)
        assertEquals(listOf(a, c), panes)
        // A restructure that ends the pair wins over the pair on screen.
        select(b)
        focus(a)
        assertEquals(listOf(b, a), panes)
        val grid = requireNotNull(layout)
        core.detachPane(grid.gridId, grid.revision, b)
        observe()
        assertEquals(a, selected)
        assertEquals(listOf(a, c), panes)
        assertNotNull(side.item(b))

        // (d / e) | f, shown as d and f with the focus on d.
        val d = openTab("four.test")
        val e = openTab("five.test")
        val f = openTab("six.test")
        split(d, f)
        drain()
        core.splitTabs(d, e, true)
        observe()
        select(f)
        assertEquals(listOf(d, f), panes)
        focus(d)
        resize(d, 0, 40, false)
        assertEquals(listOf(d, f), panes)
        assertEquals(d, selected)
        assertEquals(core.layout(f), layout)
        resize(d, 0, 40, true)
        assertEquals(listOf(d, f), panes)
        select(d)
        assertEquals(listOf(d, e), panes)
    }

    @Test
    fun liveChromiumTabRetainsItsPageWhenGivenWebKitWhileFreshPagesUsePlatformFallback() =
        runBrowser {
            core.perform(Action.GLOBAL_ENGINE, "", "Chromium")
            observe()
            val id = openTab("lake.test")
            val live = requireNotNull(current)
            val driver = RecordingDriver()
            live.driver = driver
            live.committed(live.url, true)
            live.finished(true)
            live.userInput()
            drain()
            assertEquals(Engine.Chromium, live.engine)

            requestEngine(id, "WebKit")
            drain()
            assertNull(sheet)
            assertNull(replacement)
            assertSame(live, current)
            assertTrue(live.alive && live.edited && !live.recovered)
            assertEquals(Engine.Chromium, live.engine)
            assertEquals("WebKit", row?.tabEngine)
            assertEquals("WebKit", row?.requested)
            assertEquals(Engine.Chromium, reloadEngine(requireNotNull(row)))

            reload()
            drain()
            assertNull(replacement)
            assertSame(live, current)
            assertEquals(1, driver.reloads)

            open("ridge.test/path", id)
            drain()
            assertNull(replacement)
            assertSame(live, current)
            assertEquals(listOf("https://ridge.test/path"), driver.loaded)

            // Fresh pages keep existing platform fallback for WebKit.
            core.perform(Action.GLOBAL_ENGINE, "", "WebKit")
            observe()
            openTab("fresh.test")
            assertEquals(Engine.Chromium, current?.engine)
            assertEquals("WebKit", row?.requested)

            // Returning a live Chromium tab to Inherit follows a chosen default.
            preferGecko()
            select(id)
            assertSame(live, current)
            requestEngine(id, "Inherit")
            assertEquals(Card.ConfirmEngine, sheet?.card)
            assertEquals(Engine.Gecko, sheet?.switch?.engine)
            dismiss()

            // Without one it already runs in the platform default.
            core.perform(Action.GLOBAL_ENGINE, "", "Inherit")
            observe()
            requestEngine(id, "Inherit")
            drain()
            assertNull(sheet)
            assertNull(replacement)
            assertSame(live, current)

            // When Chromium cannot be used locally, WebKit falls back to GeckoView.
            val restricted = BrowserState(core, profiles = false)
            try {
                assertEquals(Engine.Gecko, restricted.localEngine("WebKit", Engine.Chromium))
            } finally {
                restricted.close()
            }
        }

    @Test
    fun failedOrCancelledReplacementRoutesReloadAndTypedAddressToRunningEngineUntilCleared() =
        runBrowser {
            preferGecko()
            val id = openTab("lake.test")
            val live = requireNotNull(current)
            val driver = RecordingDriver()
            live.driver = driver
            live.committed(live.url, true)
            live.finished(true)
            drain()
            assertEquals(Engine.Gecko, live.engine)

            // Failed hidden replacement keeps the synced preference but suppresses implicit
            // retries.
            requestEngine(id, "Chromium")
            drain()
            val failed = requireNotNull(replacement)
            assertEquals(Engine.Chromium, failed.engine)
            failed.started()
            failed.finished(false)
            settleSwitch(failed)
            drain()
            assertFalse(failed.alive)
            assertNull(replacement)
            assertSame(live, current)
            assertEquals("Chromium", row?.tabEngine)
            assertEquals("Chromium", row?.requested)
            assertEquals(Engine.Gecko, reloadEngine(requireNotNull(row)))

            reload()
            drain()
            assertNull(replacement)
            assertSame(live, current)
            assertEquals(1, driver.reloads)

            open("ridge.test/trail", id)
            drain()
            assertNull(replacement)
            assertSame(live, current)
            assertEquals(listOf("https://ridge.test/trail"), driver.loaded)

            // Explicit re-selection clears suppression and starts a new replacement.
            requestEngine(id, "Chromium")
            drain()
            val retried = requireNotNull(replacement)
            assertEquals(Engine.Chromium, retried.engine)

            // Explicit cancellation also suppresses implicit retries while keeping the preference.
            cancelSwitch()
            assertFalse(retried.alive)
            assertNull(replacement)
            assertEquals("Chromium", row?.requested)
            assertEquals(Engine.Gecko, reloadEngine(requireNotNull(row)))

            reload()
            drain()
            assertNull(replacement)
            assertEquals(2, driver.reloads)

            open("creek.test", id)
            drain()
            assertNull(replacement)
            assertEquals(listOf("https://ridge.test/trail", "https://creek.test/"), driver.loaded)

            // A remote change of effective preference clears suppression even if changed back.
            core.perform(Action.TAB_ENGINE, id, "Inherit")
            observe()
            core.perform(Action.TAB_ENGINE, id, "Chromium")
            observe()
            reload()
            drain()
            val pending = requireNotNull(replacement)
            assertEquals(Engine.Chromium, pending.engine)

            // Existing behavior during a real pending launch is preserved.
            open("peak.test", id)
            drain()
            assertFalse(pending.alive)
            val updated = requireNotNull(replacement)
            assertEquals(Engine.Chromium, updated.engine)
            assertEquals("https://peak.test/", updated.url)
            assertEquals(2, driver.loaded.size)
            cancelSwitch()
        }

    @Test
    fun suppressedSwitchStillGuardsEditedPagesOnExplicitReselectionAndStaleChoices() = runBrowser {
        preferGecko()
        val id = openTab("editor.test")
        val live = requireNotNull(current)
        val driver = RecordingDriver()
        live.driver = driver
        live.committed(live.url, true)
        live.finished(true)
        live.userInput()
        drain()

        core.perform(Action.GLOBAL_ENGINE, "", "Chromium")
        observe()
        reload()
        assertEquals(Card.ConfirmEngine, sheet?.card)
        applyEngine(requireNotNull(sheet?.switch))
        drain()
        assertNotNull(replacement)

        // Explicit cancel via Back suppresses implicit retries on the live edited page.
        assertTrue(back())
        assertNull(replacement)
        assertSame(live, current)
        assertTrue(live.alive && live.edited && !live.recovered)
        assertEquals("Chromium", row?.requested)

        reload()
        drain()
        assertNull(sheet)
        assertNull(replacement)
        assertEquals(1, driver.reloads)

        open("notes.test", id)
        drain()
        assertNull(sheet)
        assertNull(replacement)
        assertEquals(listOf("https://notes.test/"), driver.loaded)

        // Explicit re-selection still guards the edited page; dismissing keeps suppression intact.
        requestEngine(id, "Chromium")
        assertEquals(Card.ConfirmEngine, sheet?.card)
        dismiss()
        reload()
        drain()
        assertNull(sheet)
        assertNull(replacement)
        assertEquals(2, driver.reloads)

        // Stale confirmation after a peer navigation cannot load or overwrite the new document.
        requestEngine(id, "Chromium")
        val stale = requireNotNull(sheet?.switch)
        core.navigate(id, requireNotNull(row).navigationId, "https://peer.test/")
        applyEngine(stale)
        drain()
        assertNull(replacement)
        assertEquals("Inherit", side.item(id)?.tabEngine)
        assertEquals("peer.test", side.item(id)?.host)
        assertSame(live, tabs[recovered.single()])
    }

    /** Opens a loaded page in a new Space called Work and leaves it selected. */
    private suspend fun BrowserState.openWork(): Pair<String, String> {
        val work = core.createSpace("Work")
        observe()
        changeSpace(work)
        val tab = openTab("report.test")
        val page = requireNotNull(current)
        page.committed(page.url, true)
        page.finished(true)
        drain()
        assertEquals(work, side.spaceId)
        return work to tab
    }

    @Test
    fun newTabOpensInItsSpaceAfterAPeerMovesThePageBehindIt() = runBrowser {
        val home = side.spaceId
        val (work, moved) = openWork()
        val page = requireNotNull(current)
        show(Card.New)
        val request = requireNotNull(sheet)
        assertEquals(work, request.space)

        core.relocate(moved, DropTarget.SPACE, home)
        observe()
        assertEquals(home, side.spaceId)
        assertSame(request, sheet)
        // Pressing the shortcut again keeps the sheet and its input.
        show(Card.New)
        assertEquals(request, sheet)

        openNew("fresh.test", request)
        assertNull(sheet)
        drain()
        assertEquals(work, side.spaceId)
        assertEquals("fresh.test", row?.host)
        assertEquals(listOf(selected), side.rows.map { it.id })
        assertEquals(listOf(moved), core.workspace(home).rows.map { it.id })
        assertEquals(work, core.preferences().spaceId)
        assertEquals(selected, core.preferences().selectedTab)

        changeSpace(home)
        assertEquals(moved, selected)
        assertSame(page, current)
        assertTrue(page.alive && !page.recovered)
    }

    @Test
    fun newTabReturnsToItsSpaceWhenThePageMovesDuringTheSave() = runBrowser {
        val home = side.spaceId
        val (work, moved) = openWork()
        show(Card.New)
        openNew("fresh.test", requireNotNull(sheet))
        core.relocate(moved, DropTarget.SPACE, home)
        drain()
        assertEquals(work, side.spaceId)
        assertEquals("fresh.test", row?.host)
        assertEquals(listOf(moved), core.workspace(home).rows.map { it.id })
    }

    @Test
    fun aDeliberateSpaceChangeDuringTheSaveStaysInFront() = runBrowser {
        val home = side.spaceId
        val (work, moved) = openWork()
        show(Card.New)
        openNew("fresh.test", requireNotNull(sheet))
        changeSpace(home)
        drain()
        assertEquals(home, side.spaceId)
        assertEquals("", selected)
        val rows = core.workspace(work).rows
        assertEquals(2, rows.size)
        assertEquals(moved, rows.first().id)
        assertEquals("fresh.test", rows.last().host)
    }

    @Test
    fun newTabNeverMovesToAnotherSpaceWhenItsOwnIsRemoved() = runBrowser {
        val home = side.spaceId
        val (work, moved) = openWork()
        show(Card.New)
        val request = requireNotNull(sheet)
        core.relocate(moved, DropTarget.SPACE, home)
        core.removeSpace(work)
        observe()
        drain()
        val revision = core.revision()

        openNew("fresh.test", request)
        assertSame(request, sheet)
        assertEquals("This Space is no longer available.", message)
        drain()
        assertEquals(revision, core.revision())
        assertEquals(home, side.spaceId)
        assertEquals(moved, selected)
        assertEquals(listOf(moved), side.rows.map { it.id })
    }

    @Test
    fun newTabReturnsTheInputWhenItsSpaceDisappearsDuringTheSave() = runBrowser {
        val home = side.spaceId
        val (work, moved) = openWork()
        show(Card.New)
        val request = requireNotNull(sheet)
        openNew("fresh.test", request)
        assertNull(sheet)
        core.relocate(moved, DropTarget.SPACE, home)
        core.removeSpace(work)
        drain()
        assertEquals(request.copy(hint = "fresh.test"), sheet)
        assertEquals("This Space is no longer available.", message)
        assertEquals(listOf(moved), core.workspace(home).rows.map { it.id })
    }

    @Test
    fun failedNewTabDoesNotReopenOverALaterAction() = runBrowser {
        val home = side.spaceId
        val (work, moved) = openWork()
        show(Card.New)
        openNew("fresh.test", requireNotNull(sheet))
        show(Card.History)
        dismiss()
        core.relocate(moved, DropTarget.SPACE, home)
        core.removeSpace(work)
        drain()
        assertNull(sheet)
        assertEquals("This Space is no longer available.", message)
    }

    @Test
    fun finderKeepsRankingByTheSpaceWhereNewTabWasOpened() = runBrowser {
        fun page(space: String, title: String, url: String): String {
            val visit = core.openUrl(space, url)
            core.describe(visit.id, visit.navigationId, title)
            return visit.id
        }
        val home = side.spaceId
        val (work, moved) = openWork()
        page(home, "Docs Alpha", "https://alpha.test/")
        page(work, "Docs Zulu", "https://zulu.test/")
        observe()
        show(Card.New)
        val request = requireNotNull(sheet)
        fun tabs() =
            suggestions(request, "docs", emptyList())
                .filter { it.detail.startsWith("Switch to tab") }
                .map { it.label }
        assertEquals(listOf("Docs Zulu", "Docs Alpha"), tabs())
        core.relocate(moved, DropTarget.SPACE, home)
        observe()
        assertEquals(home, side.spaceId)
        assertEquals(listOf("Docs Zulu", "Docs Alpha"), tabs())

        // An explicit tab result still goes to that tab's own Space.
        suggestions(request, "docs", emptyList()).single { it.label == "Docs Alpha" }.click()
        assertEquals(home, side.spaceId)
        assertEquals("alpha.test", row?.host)
    }

    @Test
    fun onlyOrdinaryNewTabSheetsKeepTheirSpace() = runBrowser {
        openWork()
        for (card in listOf(Card.Address, Card.History, Card.NewFolder)) {
            show(card)
            assertNull(sheet?.space)
        }
        core.createIsolated("Studio").use { studio ->
            val isolated = BrowserState(studio)
            try {
                isolated.show(Card.New)
                assertEquals(Card.New, isolated.sheet?.card)
                assertNull(isolated.sheet?.space)
            } finally {
                isolated.close()
            }
        }
    }
}
