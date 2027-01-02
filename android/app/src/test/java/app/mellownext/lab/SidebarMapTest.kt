package app.mellownext.lab

import androidx.compose.ui.unit.IntRect
import app.mellownext.core.Session
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class SidebarMapTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun aNestedSplitKeepsItsProportionsAndUsesPaneOrder() {
        Session.open(folder.newFolder().path, null).use { core ->
            val home = core.sidebar().spaceId
            fun tab(name: String) = core.openUrl(home, "https://$name.test/").id
            val left = tab("left")
            val bottom = tab("bottom")
            val top = tab("top")
            core.splitTabs(left, top, false)
            core.splitTabs(top, bottom, true)
            fun resize(index: Int, percent: UByte) {
                val grid = checkNotNull(core.layout(top))
                val cut = grid.dividers[index]
                core.setDivider(grid.gridId, grid.revision, cut.id, percent, cut.vertical)
            }
            resize(0, 60u)
            resize(1, 40u)
            val layout = checkNotNull(core.layout(left))
            val tabs = core.sidebar().rows.sidebarGroups().getValue(layout.gridId)
            val cells = checkNotNull(layout.sidebarMap(tabs, 300, 50))
            assertEquals(IntRect(0, 0, 180, 125), cells[left])
            assertEquals(IntRect(180, 0, 300, 50), cells[top])
            assertEquals(IntRect(180, 50, 300, 125), cells[bottom])

            resize(0, 90u)
            val narrow = checkNotNull(core.layout(top))
            assertEquals(50, narrow.sidebarMap(tabs, 220, 50)?.get(top)?.width)
            assertNull(narrow.sidebarMap(tabs, 99, 50))
        }
    }

    @Test
    fun differentFoldersOrAnOutdatedSnapshotLeaveIndividualRows() {
        Session.open(folder.newFolder().path, null).use { core ->
            val home = core.sidebar().spaceId
            val a = core.openUrl(home, "https://a.test/").id
            val b = core.openUrl(home, "https://b.test/").id
            core.splitTabs(a, b, true)
            val layout = checkNotNull(core.layout(a))
            val tabs = core.sidebar().rows.sidebarGroups().getValue(layout.gridId)
            val first = tabs.first()
            val last = tabs.last()
            assertTrue(listOf(first, last.copy(parentId = "other")).sidebarGroups().isEmpty())
            assertTrue(listOf(first, last.copy(recovered = true)).sidebarGroups().isEmpty())
            assertNull(layout.sidebarMap(listOf(first), 250, 50))
            assertNull(layout.sidebarMap(listOf(first, last.copy(id = "changed")), 250, 50))
            assertNull(layout.copy(gridId = "new").sidebarMap(tabs, 250, 50))
        }
    }
}
