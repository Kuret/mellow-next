package app.mellownext.lab

import app.mellownext.core.DropTarget
import app.mellownext.core.Layout
import app.mellownext.core.SplitEdge
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(BrowserTestRunner::class)
@Config(application = StorageTestApplication::class, sdk = [35])
class SplitEditLifetimeTest {
    private fun window(test: suspend BrowserState.(finish: suspend () -> Unit) -> Unit) =
        runBlocking {
            val profiles = (RuntimeEnvironment.getApplication() as LabApplication).profiles
            val state = BrowserState(profiles.open(), profiles = false)
            state.profileEdits = profiles.edits
            var finished = false
            try {
                state.test {
                    state.foreground = false
                    state.finishEdits()
                    state.close()
                    finished = true
                    withTimeout(5_000) { profiles.edits.awaitFinished() }
                }
            } finally {
                if (!finished) state.close()
            }
        }

    private fun BrowserState.createSplit(name: String): Pair<String, String> {
        val first = core.openUrl(side.spaceId, "https://$name-left.test/").id
        val second = core.openUrl(side.spaceId, "https://$name-right.test/").id
        core.splitTabs(first, second, false)
        observe()
        return first to second
    }

    private fun BrowserState.createNestedSplit(name: String): Triple<String, String, String> {
        val (first, second) = createSplit(name)
        val third = core.openUrl(side.spaceId, "https://$name-third.test/").id
        core.splitTabs(second, third, true)
        observe()
        return Triple(first, second, third)
    }

    private fun BrowserState.resize(grid: Layout, percent: UByte) {
        val divider = grid.dividers.single()
        resizeDivider(
            side.spaceId,
            grid.gridId,
            grid.revision,
            divider.id,
            percent,
            divider.vertical,
        )
    }

    @Test
    fun finishingSavesAReleasedDividerAndASwapFromTheTabMenu() = window { finish ->
        val (left, _) = createSplit("resize")
        val (first, second) = createSplit("swap")
        wide = true
        select(left)
        val shown = checkNotNull(layout)
        val menu = checkNotNull(core.layout(first))

        resize(shown, 65u)
        swapPane(side.spaceId, first, menu.gridId, menu.revision)
        assertEquals(shown.revision, core.layout(left)?.revision)
        assertEquals(listOf(first, second), core.paneIds(first))
        finish()

        assertEquals(65u.toUByte(), core.layout(left)?.dividers?.single()?.firstPercent)
        assertEquals(listOf(second, first), core.paneIds(first))
    }

    @Test
    fun finishingSavesTheReleasedPaneDropWithItsOriginalPicks() = window { finish ->
        val space = side.spaceId
        val target = core.openUrl(space, "https://target.test/").id
        val added = core.openUrl(space, "https://added.test/").id
        observe()
        val picks = mutableListOf(checkNotNull(side.item(added)).pick())
        val pane = PaneTarget(checkNotNull(side.item(target)).pick(), SplitEdge.LEFT)
        dropOnPane(TabBatch(space, picks), pane, null)
        picks.clear()
        assertNull(core.layout(target))
        finish()

        assertEquals(listOf(added, target), core.paneIds(target))
    }

    @Test
    fun finishingRejectsAPaneDropIfTheGridChangedAfterRelease() = window { finish ->
        val (left, right) = createSplit("drop")
        val added = core.openUrl(side.spaceId, "https://added.test/").id
        observe()
        val grid = checkNotNull(core.layout(left))
        val divider = grid.dividers.single()
        val batch = TabBatch(side.spaceId, listOf(checkNotNull(side.item(added)).pick()))
        val pane = PaneTarget(checkNotNull(side.item(left)).pick(), SplitEdge.LEFT)
        dropOnPane(batch, pane, grid.revision)
        core.setDivider(grid.gridId, grid.revision, divider.id, 35u, divider.vertical)
        finish()

        assertEquals(listOf(left, right), core.paneIds(left))
        assertNull(core.layout(added))
    }

    @Test
    fun finishingSkipsSplitEditsAfterTheirGridChanges() = window { finish ->
        val (left, right) = createSplit("changed")
        wide = true
        select(left)
        val shown = checkNotNull(layout)
        val divider = shown.dividers.single()

        resize(shown, 65u)
        swapPane(side.spaceId, left, shown.gridId, shown.revision)
        core.setDivider(shown.gridId, shown.revision, divider.id, 35u, divider.vertical)
        val latest = checkNotNull(core.layout(left))
        finish()

        assertEquals(latest.revision, core.layout(left)?.revision)
        assertEquals(35u.toUByte(), core.layout(left)?.dividers?.single()?.firstPercent)
        assertEquals(listOf(left, right), core.paneIds(left))
    }

    @Test
    fun splitEditsNeedTheForegroundAndTheirOriginalSpace() = window { finish ->
        val (left, right) = createSplit("guarded")
        wide = true
        select(left)
        val shown = checkNotNull(layout)
        val space = side.spaceId
        val other = core.createSpace("Other")
        val divider = shown.dividers.single()

        foreground = false
        resize(shown, 65u)
        swapPane(space, left, shown.gridId, shown.revision)
        foreground = true
        resizeDivider(other, shown.gridId, shown.revision, divider.id, 70u, divider.vertical)
        swapPane(other, left, shown.gridId, shown.revision)
        drain()
        assertEquals(shown.revision, core.layout(left)?.revision)

        resize(shown, 65u)
        swapPane(space, left, shown.gridId, shown.revision)
        changeSpace(other)
        assertEquals(other, side.spaceId)
        finish()

        assertEquals(shown.revision, core.layout(left)?.revision)
        assertEquals(listOf(left, right), core.paneIds(left))
    }

    @Test
    fun finishingSavesSplitSelectedWithItsOriginalPicks() = window { finish ->
        val space = side.spaceId
        val left = core.openUrl(space, "https://pick-left.test/").id
        val right = core.openUrl(space, "https://pick-right.test/").id
        observe()
        val picks =
            mutableListOf(
                checkNotNull(side.item(right)).pick(),
                checkNotNull(side.item(left)).pick(),
            )
        splitSelected(TabBatch(space, picks), stacked = true)
        picks.clear()
        assertNull(core.layout(left))
        finish()

        val grid = checkNotNull(core.layout(left))
        assertEquals(listOf(left, right), core.paneIds(left))
        assertTrue(grid.dividers.single().vertical)
        assertTrue(tabs.isEmpty())
    }

    @Test
    fun finishingRejectsSplitSelectedIfATabMovedAfterSubmission() = window { finish ->
        val space = side.spaceId
        val left = core.openUrl(space, "https://move-left.test/").id
        val right = core.openUrl(space, "https://move-right.test/").id
        observe()
        val leftRow = checkNotNull(side.item(left))
        val rightRow = checkNotNull(side.item(right))
        splitSelected(TabBatch(space, listOf(leftRow.pick(), rightRow.pick())), stacked = false)
        core.placeRow(leftRow.id, leftRow.positionId, space, DropTarget.AFTER, rightRow.id)
        finish()

        assertNull(core.layout(left))
        assertNull(core.layout(right))
    }

    @Test
    fun finishingSavesDetachPaneAndRemoveSplitFromTheTabMenu() = window { finish ->
        val (first, second, third) = createNestedSplit("detach")
        val (a, b) = createSplit("remove")
        val nested = checkNotNull(core.layout(first))
        val pair = checkNotNull(core.layout(a))

        detachPane(side.spaceId, first, nested.gridId, nested.revision)
        removeSplit(side.spaceId, pair.gridId, pair.revision)
        assertEquals(listOf(first, second, third), core.paneIds(first))
        assertEquals(listOf(a, b), core.paneIds(a))
        finish()

        assertNull(core.layout(first))
        assertEquals(listOf(second, third), core.paneIds(second))
        assertNull(core.layout(a))
        assertNull(core.layout(b))
    }

    @Test
    fun finishingSkipsDetachPaneAndRemoveSplitAfterTheirGridChanges() = window { finish ->
        val (first, second, third) = createNestedSplit("stale-detach")
        val (a, b) = createSplit("stale-remove")
        val nested = checkNotNull(core.layout(first))
        val pair = checkNotNull(core.layout(a))
        val nestedDivider = nested.dividers.first()
        val pairDivider = pair.dividers.single()

        detachPane(side.spaceId, first, nested.gridId, nested.revision)
        removeSplit(side.spaceId, pair.gridId, pair.revision)
        core.setDivider(
            nested.gridId,
            nested.revision,
            nestedDivider.id,
            35u,
            nestedDivider.vertical,
        )
        core.setDivider(pair.gridId, pair.revision, pairDivider.id, 35u, pairDivider.vertical)
        val latestNested = checkNotNull(core.layout(first))
        val latestPair = checkNotNull(core.layout(a))
        finish()

        assertEquals(latestNested.revision, core.layout(first)?.revision)
        assertEquals(listOf(first, second, third), core.paneIds(first))
        assertEquals(latestPair.revision, core.layout(a)?.revision)
        assertEquals(listOf(a, b), core.paneIds(a))
    }

    @Test
    fun splitSelectedAndRemovalPreserveForegroundSelectionAndSpaceGuards() = window { finish ->
        val space = side.spaceId
        val left = core.openUrl(space, "https://sel-left.test/").id
        val right = core.openUrl(space, "https://sel-right.test/").id
        val third = core.openUrl(space, "https://bg-first.test/").id
        val fourth = core.openUrl(space, "https://bg-second.test/").id
        observe()

        // Keeps an already-selected member of the batch and clears the selection.
        select(right)
        toggleMark(left)
        toggleMark(right)
        splitSelected(checkNotNull(selection.snapshot(side)), stacked = false)
        drain()
        assertEquals(right, selected)
        assertFalse(selection.enabled)
        assertEquals(listOf(left, right), core.paneIds(left))

        // Backgrounding after submission still persists the split without stealing focus.
        val backgroundBatch =
            TabBatch(
                space,
                listOf(
                    checkNotNull(side.item(third)).pick(),
                    checkNotNull(side.item(fourth)).pick(),
                ),
            )
        splitSelected(backgroundBatch, stacked = true)
        foreground = false
        drain()
        assertEquals(listOf(third, fourth), core.paneIds(third))
        assertEquals(right, selected)
        assertFalse(third in tabs)
        assertFalse(fourth in tabs)

        // Detaching a pane in the foreground preserves focus and clears selection.
        foreground = true
        val (first, second, extra) = createNestedSplit("live-detach")
        val nested = checkNotNull(core.layout(first))
        select(first)
        toggleMark(extra)
        detachPane(space, first, nested.gridId, nested.revision)
        drain()
        assertEquals(first, selected)
        assertNull(layout)
        assertFalse(selection.enabled)
        assertEquals(listOf(second, extra), core.paneIds(second))

        // Background submissions and Space switches drop unstarted edits.
        val other = core.createSpace("Other")
        val fifth = core.openUrl(space, "https://guard-first.test/").id
        val sixth = core.openUrl(space, "https://guard-second.test/").id
        observe()
        val guardedBatch =
            TabBatch(
                space,
                listOf(
                    checkNotNull(side.item(fifth)).pick(),
                    checkNotNull(side.item(sixth)).pick(),
                ),
            )
        val remaining = checkNotNull(core.layout(second))
        val firstPair = checkNotNull(core.layout(left))

        foreground = false
        splitSelected(guardedBatch, stacked = false)
        detachPane(space, second, remaining.gridId, remaining.revision)
        removeSplit(space, firstPair.gridId, firstPair.revision)
        drain()
        assertNull(core.layout(fifth))
        assertEquals(listOf(second, extra), core.paneIds(second))
        assertEquals(listOf(left, right), core.paneIds(left))

        foreground = true
        splitSelected(guardedBatch, stacked = false)
        detachPane(space, second, remaining.gridId, remaining.revision)
        removeSplit(space, firstPair.gridId, firstPair.revision)
        changeSpace(other)
        assertEquals(other, side.spaceId)
        finish()

        assertNull(core.layout(fifth))
        assertEquals(listOf(second, extra), core.paneIds(second))
        assertEquals(listOf(left, right), core.paneIds(left))
    }

    @Test
    fun finishingSavesSplitWithPartnerForFreshAndNestedSplits() = window { finish ->
        val space = side.spaceId
        val top = core.openUrl(space, "https://partner-top.test/").id
        val bottom = core.openUrl(space, "https://partner-bottom.test/").id
        val (left, right) = createSplit("partner-nested")
        val third = core.openUrl(space, "https://partner-third.test/").id
        observe()
        val existing = checkNotNull(core.layout(left))

        // Keeps target-first ordering even when the target sits below its partner in the sidebar.
        split(bottom, top, stacked = true)
        split(
            space,
            checkNotNull(side.item(left)).pick(),
            checkNotNull(side.item(third)).pick(),
            stacked = true,
            revision = existing.revision,
        )
        assertNull(core.layout(bottom))
        assertEquals(listOf(left, right), core.paneIds(left))
        finish()

        val pair = checkNotNull(core.layout(bottom))
        assertEquals(listOf(bottom, top), core.paneIds(bottom))
        assertTrue(pair.dividers.single().vertical)
        assertEquals(existing.gridId, core.layout(left)?.gridId)
        assertEquals(listOf(left, third, right), core.paneIds(left))
        assertTrue(tabs.isEmpty())
    }

    @Test
    fun finishingRejectsStalePartnerSplits() = window { finish ->
        val space = side.spaceId
        val other = core.createSpace("Other")
        val movedA = core.openUrl(space, "https://space-a.test/").id
        val movedB = core.openUrl(space, "https://space-b.test/").id
        val shiftedA = core.openUrl(space, "https://shift-a.test/").id
        val shiftedB = core.openUrl(space, "https://shift-b.test/").id
        val preA = core.openUrl(space, "https://pre-a.test/").id
        val preB = core.openUrl(space, "https://pre-b.test/").id
        val preC = core.openUrl(space, "https://pre-c.test/").id
        val partA = core.openUrl(space, "https://part-a.test/").id
        val partB = core.openUrl(space, "https://part-b.test/").id
        val partC = core.openUrl(space, "https://part-c.test/").id
        val (changedA, changedB) = createSplit("partner-changed")
        val changedC = core.openUrl(space, "https://changed-c.test/").id
        observe()

        val shiftedARow = checkNotNull(side.item(shiftedA))
        val shiftedBRow = checkNotNull(side.item(shiftedB))
        val before = checkNotNull(core.layout(changedA))
        val divider = before.dividers.single()

        split(movedA, movedB, stacked = false)
        split(shiftedA, shiftedB, stacked = false)
        split(preA, preB, stacked = false)
        split(partA, partB, stacked = false)
        split(
            space,
            checkNotNull(side.item(changedA)).pick(),
            checkNotNull(side.item(changedC)).pick(),
            stacked = true,
            revision = before.revision,
        )

        core.relocate(movedA, DropTarget.SPACE, other)
        core.relocate(movedB, DropTarget.SPACE, other)
        core.placeRow(
            shiftedARow.id,
            shiftedARow.positionId,
            space,
            DropTarget.AFTER,
            shiftedBRow.id,
        )
        core.splitTabs(preA, preC, true)
        core.splitTabs(partB, partC, false)
        core.setDivider(before.gridId, before.revision, divider.id, 35u, divider.vertical)
        val preLayout = checkNotNull(core.layout(preA))
        val partLayout = checkNotNull(core.layout(partB))
        val latest = checkNotNull(core.layout(changedA))
        finish()

        assertNull(core.layout(movedA))
        assertNull(core.layout(movedB))
        assertNull(core.layout(shiftedA))
        assertNull(core.layout(shiftedB))
        assertEquals(preLayout.revision, core.layout(preA)?.revision)
        assertEquals(listOf(preA, preC), core.paneIds(preA))
        assertNull(core.layout(preB))
        assertEquals(partLayout.revision, core.layout(partB)?.revision)
        assertEquals(listOf(partB, partC), core.paneIds(partB))
        assertNull(core.layout(partA))
        assertEquals(latest.revision, core.layout(changedA)?.revision)
        assertEquals(listOf(changedA, changedB), core.paneIds(changedA))
        assertNull(core.layout(changedC))
    }

    @Test
    fun splitWithPartnerPreservesVisibleStatePreexistingSplitsAndGuards() = window { finish ->
        val space = side.spaceId
        val first = core.openUrl(space, "https://split-first.test/").id
        val second = core.openUrl(space, "https://split-second.test/").id
        val kept = core.openUrl(space, "https://split-kept.test/").id
        val bgFirst = core.openUrl(space, "https://split-bg-first.test/").id
        val bgSecond = core.openUrl(space, "https://split-bg-second.test/").id
        val sheetFirst = core.openUrl(space, "https://split-sheet-first.test/").id
        val sheetSecond = core.openUrl(space, "https://split-sheet-second.test/").id
        observe()

        // Normal foreground completion focuses the target pane.
        select(kept)
        split(first, second, stacked = false)
        drain()
        assertEquals(first, selected)
        assertEquals(listOf(first, second), core.paneIds(first))

        // Already-split partners and mismatched split revisions are ignored without replacing
        // splits.
        val existing = checkNotNull(core.layout(first))
        split(first, second, stacked = true)
        split(kept, second, stacked = false)
        split(
            space,
            checkNotNull(side.item(first)).pick(),
            checkNotNull(side.item(kept)).pick(),
            stacked = false,
            revision = null,
        )
        split(
            space,
            checkNotNull(side.item(kept)).pick(),
            checkNotNull(side.item(bgFirst)).pick(),
            stacked = false,
            revision = existing.revision,
        )
        drain()
        assertEquals(existing.revision, core.layout(first)?.revision)
        assertEquals(listOf(first, second), core.paneIds(first))
        assertNull(core.layout(kept))

        // Backgrounding after submission still persists without stealing focus, staging pages, or
        // clearing marked tabs.
        select(kept)
        toggleMark(kept)
        split(bgFirst, bgSecond, stacked = true)
        foreground = false
        drain()
        assertEquals(listOf(bgFirst, bgSecond), core.paneIds(bgFirst))
        assertEquals(kept, selected)
        assertFalse(bgFirst in tabs)
        assertFalse(bgSecond in tabs)
        assertEquals(setOf(kept), selection.ids)

        // Opening another sheet before completion keeps both the sheet and current focus.
        foreground = true
        select(kept)
        split(sheetFirst, sheetSecond, stacked = false)
        show(Card.New)
        val openSheet = checkNotNull(sheet)
        drain()
        assertEquals(listOf(sheetFirst, sheetSecond), core.paneIds(sheetFirst))
        assertSame(openSheet, sheet)
        assertEquals(kept, selected)
        assertFalse(sheetFirst in tabs)
        assertFalse(sheetSecond in tabs)
        dismiss()

        // Background submissions, wrong-Space submissions, and Space switches drop unstarted edits.
        val other = core.createSpace("Other")
        val guardA = core.openUrl(space, "https://split-guard-a.test/").id
        val guardB = core.openUrl(space, "https://split-guard-b.test/").id
        observe()

        foreground = false
        split(guardA, guardB)
        foreground = true
        split(other, checkNotNull(side.item(guardA)).pick(), checkNotNull(side.item(guardB)).pick())
        drain()
        assertNull(core.layout(guardA))

        split(guardA, guardB)
        changeSpace(other)
        assertEquals(other, side.spaceId)
        finish()

        assertNull(core.layout(guardA))
        assertNull(core.layout(guardB))
    }
}
