package app.mellownext.lab

import app.mellownext.core.Action
import app.mellownext.core.CloseReview
import app.mellownext.core.DropTarget
import app.mellownext.core.LabException
import app.mellownext.core.Row
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(BrowserTestRunner::class)
@Config(application = StorageTestApplication::class, sdk = [35])
class SelectionEditLifetimeTest {
    private fun window(test: suspend BrowserState.(finish: suspend () -> Unit) -> Unit) =
        runBlocking {
            val profiles = (RuntimeEnvironment.getApplication() as LabApplication).profiles
            val state = BrowserState(profiles.open(), profiles = false)
            state.profileEdits = profiles.edits
            var finished = false
            try {
                state.test {
                    // Tests control the writer by draining explicitly. Anything queued
                    // after the last drain is still waiting when this window finishes.
                    state.finishEdits()
                    state.close()
                    finished = true
                    withTimeout(5_000) { profiles.edits.awaitFinished() }
                }
            } finally {
                if (!finished) state.close()
            }
        }

    private fun BrowserState.openTabs(vararg names: String): List<Row> {
        val ids = names.map { core.openUrl(side.spaceId, "https://$it.test/").id }
        observe()
        return ids.map { checkNotNull(side.item(it)) }
    }

    private suspend fun BrowserState.review(vararg rows: Row): CloseReview {
        rows.forEach { toggleMark(it.id) }
        showSelection()
        reviewSelection(checkNotNull(sheet?.batch))
        drain()
        assertEquals(Card.ConfirmClose, sheet?.card)
        return checkNotNull(sheet?.close)
    }

    @Test
    fun finishingMovesThePickedTabsIntoTheFolderInSidebarOrder() = window { finish ->
        val space = side.spaceId
        val (left, middle, right) = openTabs("left", "middle", "right")
        val folder = core.folderWithTabs(space, "", "Reading", emptyList())
        core.splitTabs(left.id, right.id, true)
        val grid = checkNotNull(core.layout(left.id)).gridId
        observe()
        val picks = mutableListOf(right.pick(), left.pick())
        place(TabBatch(space, picks), DropTarget.INSIDE, folder)
        picks.clear()
        finish()

        val rows = core.workspace(space).rows
        assertEquals(listOf(left.id, right.id), rows.filter { it.parentId == folder }.map { it.id })
        assertEquals("", rows.single { it.id == middle.id }.parentId)
        assertEquals(grid, core.layout(right.id)?.gridId)
        assertTrue(tabs.isEmpty())
    }

    @Test
    fun finishingSavesMenuMovesToASpaceAndInAndOutOfEssentials() = window { finish ->
        val space = side.spaceId
        val other = core.createSpace("Travel")
        val (left, right, added, removed) = openTabs("left", "right", "added", "removed")
        core.splitTabs(left.id, right.id, false)
        core.relocate(removed.id, DropTarget.ESSENTIALS, "")
        observe()

        move(side.pick(checkNotNull(side.item(left.id))), space, DropTarget.SPACE, other)
        move(side.pick(checkNotNull(side.item(added.id))), space, DropTarget.ESSENTIALS)
        move(side.pick(checkNotNull(side.item(removed.id))), space, DropTarget.SPACE, space)
        assertNotNull(core.layout(left.id))
        finish()

        assertEquals(listOf(left.id), core.workspace(other).rows.map { it.id })
        assertEquals(listOf(right.id, removed.id), core.workspace(space).rows.map { it.id })
        assertEquals(listOf(added.id), core.sidebar().essentials.map { it.id })
        assertNull(core.layout(left.id))
        assertNull(core.layout(right.id))
    }

    @Test
    fun finishingKeepsASplitCreatedWhileACrossSpaceMoveWaited() = window { finish ->
        val source = side.spaceId
        val destination = core.createSpace("Travel")
        val (moved, companion) = openTabs("moved", "companion")
        assertNull(core.layout(moved.id))
        move(moved.pick(), source, DropTarget.SPACE, destination)
        assertTrue(core.workspace(destination).rows.isEmpty())

        // Apply the layout edit directly to model a peer edit that has already arrived.
        core.splitTabs(moved.id, companion.id, false)
        val layout = checkNotNull(core.layout(moved.id))
        val movedRow = core.workspace(source).rows.single { it.id == moved.id }
        assertEquals(moved.positionId, movedRow.positionId)
        finish()

        assertEquals(layout, core.layout(moved.id))
        assertEquals(layout.gridId, core.layout(companion.id)?.gridId)
        assertEquals(listOf(moved.id, companion.id), core.workspace(source).rows.map { it.id })
        assertTrue(core.workspace(destination).rows.isEmpty())
    }

    @Test
    fun finishingKeepsANestedSplitAddedAfterCollapsedFolderPickup() = window { finish ->
        val source = side.spaceId
        val destination = core.createSpace("Travel")
        val outer = core.folderWithTabs(source, "", "Projects", emptyList())
        val inner = core.folderWithTabs(source, outer, "Notes", emptyList())
        val (seenA, seenB, nested, companion) = openTabs("seen-a", "seen-b", "nested", "companion")
        core.relocate(seenA.id, DropTarget.INSIDE, outer)
        core.relocate(seenB.id, DropTarget.INSIDE, inner)
        core.relocate(nested.id, DropTarget.INSIDE, inner)
        core.splitTabs(seenA.id, seenB.id, false)
        val existing = checkNotNull(core.layout(seenA.id))
        observe()
        collapse(outer)
        collapse(inner)

        show(Card.Tab, outer)
        show(Card.Move, outer)
        val pickup = checkNotNull(sheet?.pickup)
        val outerRow = checkNotNull(side.item(outer))
        assertEquals(outer, pickup.pick.id)
        assertEquals(outerRow.positionId, pickup.pick.positionId)
        assertEquals(listOf(existing.gridId), pickup.pick.gridIds)

        move(pickup.pick, pickup.space, DropTarget.SPACE, destination)
        assertTrue(core.workspace(destination).rows.isEmpty())

        // Apply the layout edit directly to model a peer edit that has already arrived.
        core.splitTabs(nested.id, companion.id, false)
        val added = checkNotNull(core.layout(nested.id))
        pickup.pick.gridIds = listOf(existing.gridId, added.gridId)
        assertEquals(
            outerRow.positionId,
            core.workspace(source).rows.single { it.id == outer }.positionId,
        )
        finish()

        assertEquals(added, core.layout(nested.id))
        assertEquals(added.gridId, core.layout(companion.id)?.gridId)
        assertEquals(existing, core.layout(seenA.id))
        assertEquals(existing.gridId, core.layout(seenB.id)?.gridId)
        assertTrue(core.workspace(destination).rows.isEmpty())
        val rows = core.workspace(source).rows
        assertEquals("", rows.single { it.id == outer }.parentId)
        assertEquals(outer, rows.single { it.id == inner }.parentId)
        assertEquals(inner, rows.single { it.id == nested.id }.parentId)
        assertTrue(tabs.isEmpty())
    }

    @Test
    fun finishingRejectsMenuMovesIfTheirSourcesMoved() = window { finish ->
        val space = side.spaceId
        val other = core.createSpace("Travel")
        val folder = core.folderWithTabs(space, "", "Reading", emptyList())
        val (away, added, removed) = openTabs("away", "added", "removed")
        core.relocate(removed.id, DropTarget.ESSENTIALS, "")
        observe()

        move(away.pick(), space, DropTarget.SPACE, other)
        move(added.pick(), space, DropTarget.ESSENTIALS)
        move(checkNotNull(side.item(removed.id)).pick(), space, DropTarget.SPACE, space)
        core.relocate(away.id, DropTarget.INSIDE, folder)
        core.relocate(added.id, DropTarget.INSIDE, folder)
        core.relocate(removed.id, DropTarget.SPACE, other)
        finish()

        val inside = core.workspace(space).rows.filter { it.parentId == folder }
        assertEquals(listOf(away.id, added.id), inside.map { it.id })
        assertEquals(listOf(removed.id), core.workspace(other).rows.map { it.id })
        assertTrue(core.sidebar().essentials.isEmpty())
    }

    @Test
    fun aMenuMoveCannotLeaveALockedOrDifferentSpace() = window { finish ->
        val space = side.spaceId
        val other = core.createSpace("Travel")
        val (tab) = openTabs("tab")
        move(tab.pick(), other, DropTarget.ESSENTIALS)
        drain()
        assertEquals(listOf(tab.id), core.workspace(space).rows.map { it.id })

        move(tab.pick(), space, DropTarget.SPACE, other)
        core.lock()
        finish()
        core.unlock()

        assertEquals(listOf(tab.id), core.workspace(space).rows.map { it.id })
        assertTrue(core.workspace(other).rows.isEmpty())
        assertTrue(core.sidebar().essentials.isEmpty())
    }

    @Test
    fun finishingAppliesQueuedRelativeMovesUnlessTheirTargetMoved() = window { finish ->
        val space = side.spaceId
        val folder = core.folderWithTabs(space, "", "Reading", emptyList())
        val (first, second, stale, sibling) = openTabs("first", "second", "stale", "sibling")
        core.relocate(sibling.id, DropTarget.INSIDE, folder)
        observe()

        moveRelative(space, Action.MOVE_UP, second.id, second.positionId)
        moveRelative(space, Action.MOVE_DOWN, stale.id, stale.positionId)
        core.relocate(stale.id, DropTarget.BEFORE, sibling.id)
        finish()

        val rows = core.workspace(space).rows
        assertEquals(
            listOf(folder, second.id, first.id),
            rows.filter { it.parentId.isEmpty() }.map { it.id },
        )
        assertEquals(
            listOf(stale.id, sibling.id),
            rows.filter { it.parentId == folder }.map { it.id },
        )
        assertTrue(tabs.isEmpty())
    }

    @Test
    fun aRelativeMoveCannotRunFromALockedOrDifferentSpace() = window { finish ->
        val space = side.spaceId
        val other = core.createSpace("Travel")
        val (first, second) = openTabs("first", "second")

        moveRelative(other, Action.MOVE_UP, second.id, second.positionId)
        drain()
        assertEquals(listOf(first.id, second.id), core.workspace(space).rows.map { it.id })

        moveRelative(space, Action.MOVE_UP, second.id, second.positionId)
        core.lock()
        finish()
        core.unlock()

        assertEquals(listOf(first.id, second.id), core.workspace(space).rows.map { it.id })
    }

    @Test
    fun aMenuMoveKeepsTheSelectedAndMarkedTabs() = window {
        val space = side.spaceId
        val (kept, moved) = openTabs("kept", "moved")
        select(kept.id)
        drain()
        toggleMark(kept.id)
        move(moved.pick(), space, DropTarget.ESSENTIALS)
        drain()

        assertEquals(listOf(moved.id), side.essentials.map { it.id })
        assertEquals(kept.id, selected)
        assertEquals(setOf(kept.id), selection.ids)

        // Moving the selected page takes the sidebar along, as before.
        val other = core.createSpace("Travel")
        observe()
        move(checkNotNull(side.item(kept.id)).pick(), space, DropTarget.SPACE, other)
        drain()
        assertEquals(other, side.spaceId)
        assertEquals(kept.id, selected)
    }

    @Test
    fun aQueuedRowMoveInvalidatesTheEntireLaterBatch() = window { finish ->
        val space = side.spaceId
        val other = core.createSpace("Travel")
        val (left, right) = openTabs("left", "right")
        place(left.pick(), space, DropTarget.SPACE, other)
        place(TabBatch(space, listOf(left.pick(), right.pick())), DropTarget.ESSENTIALS, "")
        finish()

        assertEquals(listOf(left.id), core.workspace(other).rows.map { it.id })
        assertEquals(listOf(right.id), core.workspace(space).rows.map { it.id })
        assertTrue(core.sidebar().essentials.isEmpty())
        assertTrue(tabs.isEmpty())
    }

    @Test
    fun aPeerSplitOfOneSelectedTabRejectsTheEntireBatchMoveToEssentials() = window { finish ->
        val space = side.spaceId
        val (left, right, companion) = openTabs("left", "right", "companion")
        assertNull(core.layout(left.id))
        assertNull(core.layout(right.id))

        toggleMark(left.id)
        toggleMark(right.id)
        showSelection()
        val batch = checkNotNull(sheet?.batch)
        assertEquals(listOf(left.id, right.id), batch.tabs.map { it.id })
        assertEquals(listOf(emptyList<String>(), emptyList()), batch.tabs.map { it.gridIds })

        place(batch, DropTarget.ESSENTIALS, "")
        assertTrue(core.sidebar().essentials.isEmpty())

        core.splitTabs(left.id, companion.id, false)
        val layout = checkNotNull(core.layout(left.id))
        batch.tabs.first().gridIds = listOf(layout.gridId)
        val rows = core.workspace(space).rows
        assertEquals(left.positionId, rows.single { it.id == left.id }.positionId)
        assertEquals(right.positionId, rows.single { it.id == right.id }.positionId)
        assertNull(core.layout(right.id))
        finish()

        assertEquals(layout, core.layout(left.id))
        assertEquals(layout.gridId, core.layout(companion.id)?.gridId)
        assertNull(core.layout(right.id))
        assertEquals(
            listOf(left.id, right.id, companion.id),
            core.workspace(space).rows.map { it.id },
        )
        assertTrue(core.sidebar().essentials.isEmpty())
        assertTrue(tabs.isEmpty())
    }

    @Test
    fun finishingAppliesTheReviewedCloseAndTheExactHistoryRestore() = window { finish ->
        val space = side.spaceId
        val (left, right, history, kept) = openTabs("left", "right", "history", "kept")
        core.closeTab(history.id)
        core.splitTabs(left.id, right.id, true)
        observe()
        select(kept.id)
        val token = core.savedTabs(space).single().token
        val approved = review(left, right)

        closeSelection(approved)
        restore()
        restore(token)
        finish()

        val restored = core.workspace(space).rows
        assertEquals(listOf(history.url, kept.url), restored.map { it.url })
        assertNotEquals(history.id, restored.first().id)
        assertEquals(kept.id, core.preferences().selectedTab)
        assertTrue(tabs.isEmpty())
        assertEquals("", selected)
        assertNull(layout)

        // The unbound undo stayed in the old window. The reviewed close
        // produced one undo entry for the split and consumed neither pane.
        assertEquals(setOf(left.url, right.url), core.savedTabs(space).map { it.url }.toSet())
        val reopened = core.reopen(space)
        val layout = checkNotNull(core.layout(reopened.id))
        assertTrue(layout.dividers.single().vertical)
        assertEquals(
            // Each undo places its tabs before the same surviving neighbor.
            listOf(history.url, left.url, right.url, kept.url),
            core.workspace(space).rows.map { it.url },
        )
        assertThrows(LabException.NoClosed::class.java) { core.reopen(space) }
    }

    private fun staleClose(change: BrowserState.(Row, Row) -> Unit) = window { finish ->
        val space = side.spaceId
        val (left, right) = openTabs("left", "right")
        closeSelection(review(left, right))
        change(left, right)
        finish()

        assertEquals(setOf(left.id, right.id), core.workspace(space).rows.map { it.id }.toSet())
        assertTrue(core.savedTabs(space).isEmpty())
    }

    @Test
    fun navigationAfterConfirmationInvalidatesTheEntireQueuedClose() = staleClose { left, _ ->
        core.navigate(left.id, left.navigationId, "https://changed.test/")
    }

    @Test
    fun movingATabAfterConfirmationInvalidatesTheEntireQueuedClose() = staleClose { left, right ->
        core.placeRow(left.id, left.positionId, side.spaceId, DropTarget.AFTER, right.id)
    }

    @Test
    fun aConsumedHistoryTokenCannotRestoreAnotherClosedTabAfterFinish() = window { finish ->
        val space = side.spaceId
        val (other, chosen) = openTabs("other", "chosen")
        core.closeTab(other.id)
        core.closeTab(chosen.id)
        observe()
        val token = core.savedTabs(space).single { it.url == chosen.url }.token
        restore(token)
        val newer = core.restoreTab(space, token)
        finish()

        assertEquals(listOf(newer.id), core.workspace(space).rows.map { it.id })
        assertEquals(other.url, core.savedTabs(space).single().url)
        assertTrue(tabs.isEmpty())
    }

    @Test
    fun aQuickUndoFocusesTheTabEvenWhenItsCloseIsStillQueued() = window {
        val (left, right) = openTabs("left", "right")
        select(left.id)
        drain()
        closeTab(left.id)
        restore()
        drain()

        val restored = side.rows.single { it.url == left.url }
        assertNotEquals(left.id, restored.id)
        assertEquals(restored.id, selected)
        assertEquals(restored.url, current?.url)
        assertNotNull(side.item(right.id))
    }

    @Test
    fun pausingBeforeAQueuedUndoRunsLeavesANewerClosureAlone() = window {
        val space = side.spaceId
        val (mine, newer) = openTabs("mine", "newer")
        core.closeTab(mine.id)
        observe()
        restore()

        // Close directly to model a peer edit that arrives before the undo runs.
        core.closeTab(newer.id)
        foreground = false
        drain()
        assertTrue(core.workspace(space).rows.isEmpty())
        assertEquals(setOf(mine.url, newer.url), core.savedTabs(space).map { it.url }.toSet())

        // Returning does not replay the undo. A fresh one takes the newer closure,
        // which is the tab the paused undo would have reopened.
        foreground = true
        drain()
        assertTrue(core.workspace(space).rows.isEmpty())
        restore()
        drain()
        assertEquals(listOf(newer.url), side.rows.map { it.url })
        assertEquals(mine.url, core.savedTabs(space).single().url)
    }

    @Test
    fun pausingAfterCloseThenUndoSavesTheCloseAndKeepsTheTabRecoverable() = window {
        val space = side.spaceId
        val (left, right) = openTabs("left", "right")
        closeTab(left.id)
        restore()
        foreground = false
        drain()
        assertEquals(listOf(right.id), core.workspace(space).rows.map { it.id })
        assertEquals(left.url, core.savedTabs(space).single().url)

        foreground = true
        restore()
        drain()
        assertEquals(listOf(left.url, right.url), side.rows.map { it.url })
        assertTrue(core.savedTabs(space).isEmpty())
    }

    @Test
    fun aPauseThatEndsBeforeTheQueueRunsStillAllowsCloseThenUndo() = window {
        val (left, right) = openTabs("left", "right")
        closeTab(left.id)
        restore()
        foreground = false
        foreground = true
        drain()
        assertEquals(listOf(left.url, right.url), side.rows.map { it.url })
        assertNotEquals(left.id, side.rows.first().id)
    }

    @Test
    fun aLiveRestoreKeepsTheSheetOpenedWhileItsWriteWaited() = window {
        val space = side.spaceId
        val (closed) = openTabs("closed")
        core.closeTab(closed.id)
        observe()
        restore(core.savedTabs(space).single().token)
        show(Card.New)
        val newer = checkNotNull(sheet)
        drain()

        assertSame(newer, sheet)
        assertEquals(closed.url, side.rows.single().url)
        assertEquals("", selected)
        assertTrue(tabs.isEmpty())
    }
}
