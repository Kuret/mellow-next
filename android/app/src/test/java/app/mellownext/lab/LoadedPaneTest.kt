package app.mellownext.lab

import app.mellownext.core.Row
import org.junit.Assert.*
import org.junit.Test

class LoadedPaneTest {
    private val a = LoadedPane("a", chromium = false)
    private val b = LoadedPane("b", chromium = true)

    private fun tab(id: String, index: UInt, grid: String = "shared") =
        Row(
            id,
            id,
            false,
            0u,
            "WebKit",
            "Inherit",
            grid.isNotEmpty(),
            grid,
            index,
            "page",
            false,
            "",
            "",
            "",
            false,
            false,
            50u,
            "position",
        )

    @Test
    fun swapKeepsLiveSessionsAndTheirLocalEngines() {
        val swapped = reconcilePanes(listOf(a, b), listOf(tab("a", 1u), tab("b", 0u)))
        assertSame(b, swapped.first())
        assertSame(a, swapped.last())
        assertFalse(swapped.last().chromium)
    }

    @Test
    fun closeDropsOnlyTheRemovedTab() {
        val tabs = listOf(tab("a", 0u, ""))
        val remaining = reconcilePanes(listOf(a, b), tabs)
        assertEquals(listOf(a), remaining)
        assertFalse(remaining.isSharedSplit(tabs))
        assertTrue(reconcilePanes(remaining, emptyList()).isEmpty())
    }

    @Test
    fun navigationAndCloseKeepOnlyEditedLocalPages() {
        val edited = a.copy(navigationId = "old")
        val untouched = b.copy(navigationId = "old")
        val tabs = listOf(tab("a", 0u), tab("b", 1u))
        for (next in listOf(tabs, emptyList())) {
            val result = reconcilePanes(listOf(edited, untouched), next) { it == "a" }
            assertEquals(listOf(edited.copy(localCopy = true)), result)
            assertFalse((result + b).isSharedSplit(tabs))
            assertEquals(result, reconcilePanes(result, emptyList()))
        }
    }

    @Test
    fun unrelatedSplitsNeverReorderAComparison() {
        val tabs = listOf(tab("a", 1u), tab("b", 0u, "different"))
        val current = listOf(a, b)
        assertFalse(current.isSharedSplit(tabs))
        assertEquals(current, reconcilePanes(current, tabs))
    }
}
