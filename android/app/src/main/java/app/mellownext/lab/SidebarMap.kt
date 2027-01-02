package app.mellownext.lab

import androidx.compose.ui.unit.IntRect
import app.mellownext.core.Layout
import app.mellownext.core.Row
import kotlin.math.abs
import kotlin.math.roundToInt

// Only siblings can share a line. Keep the tree order for the line itself,
// even if a swap changes the order of its cells.
internal fun List<Row>.sidebarGroups(): Map<String, List<Row>> =
    filter { it.split }
        .groupBy { it.gridId }
        .filterValues { tabs ->
            val first = tabs.first()
            tabs.size > 1 &&
                tabs.all { it.parentId == first.parentId && it.recovered == first.recovered }
        }

private const val EPSILON = .00001f

// Snap shared edges together, leaving room for the remaining touch targets.
private class Cuts(values: List<Float>) {
    private val edges = buildList<Float> {
        for (value in values.sorted()) {
            if (isEmpty() || value - last() > EPSILON) add(value)
        }
    }

    val count = edges.lastIndex

    fun fit(length: Int, minimum: Int): (Float) -> Int {
        val step = minOf(minimum, length / count)
        var previous = -step
        val positions = edges.mapIndexed { i, edge ->
            val end = length - step * (count - i)
            previous = (edge * length).roundToInt().coerceIn(previous + step, end)
            previous
        }
        return { value -> positions[edges.indexOfFirst { abs(it - value) <= EPSILON }] }
    }
}

/** Use the entire grid even on a phone showing just one of its pages. */
internal fun Layout.sidebarMap(tabs: List<Row>, width: Int, minimum: Int): Map<String, IntRect>? {
    // The session may have moved on since this sidebar snapshot was read.
    if (tabs.size < 2 || tabs.size != panes.size || tabs.any { it.gridId != gridId }) return null
    if (tabs.any { panes.getOrNull(it.paneIndex.toInt())?.tab != it.id }) return null

    val columns = Cuts(panes.flatMap { listOf(it.left, it.left + it.width) })
    val rows = Cuts(panes.flatMap { listOf(it.top, it.top + it.height) })
    val x = columns.fit(width, minimum)
    // Keep an even split compact. Allow extra height for unequal stacked panes.
    val height = minOf(rows.count * minimum * 1.4f, minimum / panes.minOf { it.height })
    val y = rows.fit(height.roundToInt(), minimum)
    return panes.associate { pane ->
        val rect =
            IntRect(
                x(pane.left),
                y(pane.top),
                x(pane.left + pane.width),
                y(pane.top + pane.height),
            )
        if (rect.width < minimum || rect.height < minimum) return null
        pane.tab to rect
    }
}
