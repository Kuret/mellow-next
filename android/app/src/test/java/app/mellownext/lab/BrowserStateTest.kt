package app.mellownext.lab

import app.mellownext.core.*
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class BrowserStateTest {
    @get:Rule val folder = TemporaryFolder()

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
    }

    @Test
    fun pendingDefaultSwitchIsCancelledIfTheRequestedEngineChangesAgain() = runBrowser {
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
}
