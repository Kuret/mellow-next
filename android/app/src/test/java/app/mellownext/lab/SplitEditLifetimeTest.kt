package app.mellownext.lab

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
}
