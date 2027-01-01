package app.mellownext.lab

import androidx.compose.ui.unit.IntRect
import app.mellownext.core.Layout
import app.mellownext.core.PanePair
import app.mellownext.core.Region
import org.junit.Assert.*
import org.junit.Test

class SplitShapeTest {
    private fun pane(tab: String, left: Float, top: Float, width: Float, height: Float) =
        Region("pane-$tab", tab, left, top, width, height, false, 0u)

    private fun divider(
        id: String,
        left: Float,
        top: Float,
        width: Float,
        height: Float,
        vertical: Boolean,
        percent: Int,
    ) = Region(id, "", left, top, width, height, vertical, percent.toUByte())

    // (a / b) | c, as the desktop's own test has it.
    private val nested =
        Layout(
            "grid",
            "1",
            listOf(
                pane("a", 0f, 0f, .5f, .5f),
                pane("b", 0f, .5f, .5f, .5f),
                pane("c", .5f, 0f, .5f, 1f),
            ),
            listOf(
                divider("across", 0f, 0f, 1f, 1f, false, 50),
                divider("down", 0f, 0f, .5f, 1f, true, 50),
            ),
            PanePair(listOf("a", "b"), true, "down"),
        )

    @Test
    fun aScreenShowsEveryPaneThatHasRoom() {
        assertEquals(listOf("a", "b", "c"), nested.project("b", wide = true, short = false))
        assertEquals(listOf("a", "b"), nested.project("b", wide = true, short = true))
        assertEquals(listOf("c"), nested.project("c", wide = true, short = true))
        assertEquals(listOf("b"), nested.project("b", wide = false, short = false))
        assertEquals(listOf("gone"), nested.project("gone", wide = true, short = false))
    }

    @Test
    fun movingAParentKeepsNestedRatiosAndSeams() {
        val shape = nested.shape(listOf("a", "b", "c"))!!.moved("across", .68f)
        val frame = SplitFrame(903, 707, 6)
        val (above, below, right) = listOf("a", "b", "c").map { frame.bounds(shape.panes[it]!!) }
        val (across, down) = shape.seams.map(frame::grip)
        assertEquals(above.width, below.width)
        assertEquals(above.bottom, down.top)
        assertEquals(down.bottom, below.top)
        assertEquals(across.left, below.right)
        assertEquals(across.right, right.left)
        assertEquals(903, right.right)
        assertEquals(707, below.bottom)
        assertEquals(.68f, shape.seams[0].share)
        assertEquals(.5f, shape.seams[1].share)
        assertEquals(above.right, down.right)
    }

    @Test
    fun aDividerStopsWhereTheSharedLayoutDoes() {
        val shape = nested.shape(listOf("a", "b", "c"))!!
        assertEquals(.1f, shape.moved("down", -3f).seams[1].share)
        val low = shape.moved("down", 3f)
        assertEquals(.9f, low.seams[1].share)
        assertEquals(shape.panes["c"], low.panes["c"])
        assertEquals(.5f, low.moved("down", .5f).panes["b"]!!.top, 1e-5f)
        assertEquals(shape, shape.moved("gone", .2f))
    }

    @Test
    fun everySavedRatioKeepsItsSize() {
        for (percent in 10..90) {
            val wide =
                Layout(
                    "grid",
                    "1",
                    listOf(
                        pane("a", 0f, 0f, percent / 100f, 1f),
                        pane("b", percent / 100f, 0f, 1 - percent / 100f, 1f),
                    ),
                    listOf(divider("across", 0f, 0f, 1f, 1f, false, percent)),
                    PanePair(listOf("a", "b"), false, "across"),
                )
            val shape = wide.shape(listOf("a", "b"))!!
            val frame = SplitFrame(992, 600, 8)
            val first = frame.bounds(shape.panes["a"]!!)
            val second = frame.bounds(shape.panes["b"]!!)
            assertEquals(IntRect(0, 0, percent * 10 - 8, 600), first)
            assertEquals(IntRect(percent * 10, 0, 992, 600), second)
        }
    }

    @Test
    fun aPairOfALargerSplitFillsTheScreen() {
        val pair = nested.shape(listOf("a", "b"))!!
        assertEquals(SplitArea(0f, 0f, 1f, .5f), pair.panes["a"])
        assertEquals(SplitArea(0f, .5f, 1f, .5f), pair.panes["b"])
        assertEquals("down", pair.seams.single().id)
        // c sits next to a branch, so moving that divider would resize a hidden pane.
        val outer = nested.copy(pair = PanePair(listOf("a", "c"), false, null))
        assertTrue(outer.shape(listOf("a", "c"))!!.seams.isEmpty())
        assertNull(nested.shape(listOf("a")))
    }
}
