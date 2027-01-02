package app.mellownext.lab

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import app.mellownext.core.DropTarget
import app.mellownext.core.Row
import app.mellownext.core.Sidebar

internal data class TabBox(val id: String, val rect: Rect, val tile: Boolean = false)

internal data class TabPosition(
    val placement: DropTarget,
    val anchor: String,
    val rect: Rect,
    val tile: Boolean = false,
)

internal fun Sidebar.descendants(item: Row): Set<String> {
    if (!item.folder) return emptySet()
    val start = rows.indexOfFirst { it.id == item.id }
    if (start < 0) return emptySet()
    val depth = rows[start].depth
    val children = mutableSetOf<String>()
    for (i in start + 1 until rows.size) {
        if (rows[i].depth <= depth) break
        children += rows[i].id
    }
    return children
}

// A map appears where its first tab sits. A later member can be separated
// from that first run by unrelated rows, which must stay below the drop.
internal fun List<Row>.splitRunEnds(): Map<String, String> {
    val ends = mutableMapOf<String, String>()
    var i = 0
    while (i < size) {
        val first = this[i++]
        if (!first.split) continue
        while (getOrNull(i)?.gridId == first.gridId) i++
        ends[first.id] = this[i - 1].id
    }
    return ends
}

// A marker always names a stable tab, folder or Space. None of the positions
// measured for this frame survive the gesture or enter the sync journal.
internal fun tabPosition(
    origin: Row,
    destination: Row,
    box: TabBox,
    pointer: Offset,
    descendants: Set<String>,
    rightToLeft: Boolean,
): TabPosition? {
    if (origin.id == destination.id || origin.folder && box.tile || destination.id in descendants)
        return null
    val rect = box.rect
    val y = (pointer.y - rect.top) / rect.height.coerceAtLeast(1f)
    val placement =
        when {
            box.tile ->
                if ((pointer.x < rect.center.x) != rightToLeft) DropTarget.BEFORE
                else DropTarget.AFTER
            destination.folder && y in 0.22f..0.78f -> DropTarget.INSIDE
            y < .5f -> DropTarget.BEFORE
            else -> DropTarget.AFTER
        }
    return TabPosition(placement, box.id, rect, box.tile)
}

internal fun edgeSpeed(y: Float, height: Float, density: Float): Float {
    if (height <= 0f || y !in 0f..height) return 0f
    val edge = minOf(height / 4f, 50f * density)
    val reach =
        when {
            y < edge -> (y - edge) / edge
            y > height - edge -> (y - height + edge) / edge
            else -> 0f
        }
    return 650f * density * reach * kotlin.math.abs(reach)
}

internal fun essentialTarget(size: Size, density: Float, rtl: Boolean): Rect {
    val width = minOf(size.width * .56f, 124f * density)
    val start = if (rtl) 0f else size.width - width
    return Rect(start, 0f, start + width, 38f * density)
}
