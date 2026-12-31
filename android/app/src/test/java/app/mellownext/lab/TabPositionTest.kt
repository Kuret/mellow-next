package app.mellownext.lab

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import app.mellownext.core.*
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class TabPositionTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun edgesPlaceBeforeOrAfterAndFolderCentersAcceptContents() {
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.sidebar().spaceId
            val parent = core.perform(Action.NEW_FOLDER, start, "Articles")
            val nested = core.perform(Action.NEW_FOLDER, start, "Shortlist")
            core.relocate(nested, DropTarget.INSIDE, parent)
            val read = core.openUrl(start, "https://birds.test/notes")
            val other = core.openUrl(start, "https://birds.test/news")
            val side = core.sidebar()
            val source = side.item(read.id)!!
            fun place(
                y: Float,
                x: Float = 90f,
                to: String = parent,
                tile: Boolean = false,
                rtl: Boolean = false,
            ): DropTarget? {
                val box = TabBox(to, Rect(30f, 20f, 150f, 80f), tile)
                return tabPosition(source, side.item(to)!!, box, Offset(x, y), emptySet(), rtl)
                    ?.placement
            }
            assertEquals(DropTarget.BEFORE, place(22f))
            assertEquals(DropTarget.INSIDE, place(42f))
            assertEquals(DropTarget.AFTER, place(76f))
            assertEquals(DropTarget.BEFORE, place(42f, to = other.id))
            assertEquals(DropTarget.AFTER, place(69f, to = other.id))
            assertEquals(DropTarget.BEFORE, place(76f, 32f, other.id, true))
            assertEquals(DropTarget.AFTER, place(22f, 32f, other.id, true, true))
            assertEquals(DropTarget.AFTER, place(22f, 145f, other.id, true))
            assertNull(place(40f, to = read.id))
            val folder = side.item(parent)!!
            val descendants = side.descendants(folder)
            assertEquals(setOf(nested), descendants)
            assertNull(
                tabPosition(
                    folder,
                    side.item(nested)!!,
                    TabBox(nested, Rect.Zero),
                    Offset.Zero,
                    descendants,
                    false,
                )
            )
            assertNull(
                tabPosition(
                    folder,
                    source,
                    TabBox(read.id, Rect.Zero, true),
                    Offset.Zero,
                    descendants,
                    false,
                )
            )
        }
    }

    @Test
    fun aDropIsOneEditAndDoesNotLoadTheTab() {
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.sidebar().spaceId
            val parent = core.perform(Action.NEW_FOLDER, start, "Articles")
            val tab = core.openUrl(start, "https://birds.test/notes")
            val state = BrowserState(core)
            try {
                state.revealing = true
                state.collapse(parent)
                val picked = state.side.pick(state.side.item(tab.id)!!)
                state.place(picked, start, DropTarget.INSIDE, parent)
                assertEquals("", state.side.item(tab.id)?.parentId)
                runBlocking { state.drain() }
                assertEquals(parent, state.side.item(tab.id)?.parentId)
                assertFalse(parent in state.folded)
                state.place(picked, start, DropTarget.ESSENTIALS, "")
                runBlocking { state.drain() }
                assertNotNull(state.message)
                assertTrue(
                    state.tabs.isEmpty() && state.side.essentials.isEmpty() && state.revealing
                )
                assertEquals(parent, state.side.item(tab.id)?.parentId)
            } finally {
                state.close()
            }
        }
    }

    @Test
    fun folderPickCapturesUniqueDescendantGridsEvenWhenCollapsedAndAcrossMenus() {
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.sidebar().spaceId
            val outer = core.folderWithTabs(start, "", "Projects", emptyList())
            val inner = core.folderWithTabs(start, outer, "Notes", emptyList())
            val seenA = core.openUrl(start, "https://seen-a.test/")
            val seenB = core.openUrl(start, "https://seen-b.test/")
            val nested = core.openUrl(start, "https://nested.test/")
            val companion = core.openUrl(start, "https://companion.test/")
            core.relocate(seenA.id, DropTarget.INSIDE, outer)
            core.relocate(seenB.id, DropTarget.INSIDE, inner)
            core.relocate(nested.id, DropTarget.INSIDE, inner)
            core.splitTabs(seenA.id, seenB.id, false)
            val existing = checkNotNull(core.layout(seenA.id)).gridId
            val state = BrowserState(core)
            try {
                state.collapse(outer)
                state.collapse(inner)
                assertEquals(listOf(existing), state.side.pick(state.side.item(seenA.id)!!).gridIds)
                assertEquals(
                    emptyList<String>(),
                    state.side.pick(state.side.item(nested.id)!!).gridIds,
                )

                state.show(Card.Tab, outer)
                val initial = checkNotNull(state.sheet?.pickup)
                assertEquals(listOf(existing), initial.pick.gridIds)

                core.splitTabs(nested.id, companion.id, false)
                val added = checkNotNull(core.layout(nested.id)).gridId
                state.observe()

                state.show(Card.Move, outer)
                assertEquals(initial, state.sheet?.pickup)
                state.show(Card.Position, outer)
                assertEquals(initial, state.sheet?.pickup)

                state.dismiss()
                state.show(Card.Move, outer)
                assertEquals(
                    listOf(existing, added),
                    checkNotNull(state.sheet?.pickup).pick.gridIds,
                )
            } finally {
                state.close()
            }
        }
    }

    @Test
    fun edgeScrollingIsSymmetricAndStopsOutsideTheSidebar() {
        assertTrue(edgeSpeed(4f, 100f, 1f) < edgeSpeed(23f, 100f, 1f))
        assertEquals(-edgeSpeed(4f, 100f, 1f), edgeSpeed(96f, 100f, 1f), .01f)
        for (y in listOf(-1f, 50f, 120f)) assertEquals(0f, edgeSpeed(y, 100f, 1f), .01f)
    }
}
