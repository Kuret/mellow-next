package app.mellownext.lab

import androidx.compose.ui.unit.IntRect
import app.mellownext.core.Layout
import app.mellownext.core.Region
import kotlin.math.roundToInt

/** The limits of a divider in the shared layout. Every device accepts the same range. */
internal val DIVIDER_RANGE = .1f..(.9f)

/** A part of the split, from 0 to 1 in each direction. */
internal data class SplitArea(val left: Float, val top: Float, val width: Float, val height: Float)

internal data class Seam(
    val id: String,
    val area: SplitArea,
    val vertical: Boolean,
    val share: Float,
)

/**
 * The visible panes and the dividers between them. It uses the same rules as the desktop's
 * layout.rs, so a split has the same proportions on both. The shared tree never changes to fit the
 * screen.
 */
internal data class SplitShape(val panes: Map<String, SplitArea>, val seams: List<Seam>) {
    /** Moves one divider. Splits inside the two halves keep their own proportions. */
    fun moved(id: String, share: Float): SplitShape {
        val seam = seams.firstOrNull { it.id == id } ?: return this
        val target = share.coerceIn(DIVIDER_RANGE)
        val whole = seam.area
        val start = if (seam.vertical) whole.top else whole.left
        val length = if (seam.vertical) whole.height else whole.width
        val end = start + length
        val from = start + length * seam.share
        val to = start + length * target
        fun map(at: Float) =
            if (at <= from) start + (at - start) * (to - start) / (from - start)
            else to + (at - from) * (end - to) / (end - from)
        fun SplitArea.follow(): SplitArea {
            val slack = 1e-5f
            val inside =
                left >= whole.left - slack &&
                    top >= whole.top - slack &&
                    left + width <= whole.left + whole.width + slack &&
                    top + height <= whole.top + whole.height + slack
            return when {
                !inside -> this
                seam.vertical -> map(top).let { copy(top = it, height = map(top + height) - it) }
                else -> map(left).let { copy(left = it, width = map(left + width) - it) }
            }
        }
        return SplitShape(
            panes.mapValues { it.value.follow() },
            seams.map {
                if (it.id == id) it.copy(share = target) else it.copy(area = it.area.follow())
            },
        )
    }
}

private val whole = SplitArea(0f, 0f, 1f, 1f)

private fun Region.area() = SplitArea(left, top, width, height)

/** Where the visible panes go. Null when one page fills the canvas. */
internal fun Layout.shape(visible: List<String>): SplitShape? {
    if (visible.size < 2) return null
    if (visible.size == panes.size)
        return SplitShape(
            panes.associate { it.tab to it.area() },
            dividers.map { Seam(it.id, it.area(), it.vertical, it.firstPercent.toInt() / 100f) },
        )
    // Two panes of a larger split. Without a divider of their own they get half each.
    val seam =
        dividers
            .firstOrNull { it.id == pair.dividerId }
            ?.let { Seam(it.id, whole, pair.vertical, it.firstPercent.toInt() / 100f) }
    val share = seam?.share ?: .5f
    val (first, second) =
        if (pair.vertical) whole.copy(height = share) to whole.copy(top = share, height = 1 - share)
        else whole.copy(width = share) to whole.copy(left = share, width = 1 - share)
    return SplitShape(mapOf(visible[0] to first, visible[1] to second), listOfNotNull(seam))
}

/** Places a split on a canvas in pixels, with a gap between neighboring panes. */
internal class SplitFrame(width: Int, height: Int, private val gap: Int) {
    private val across = width + gap
    private val down = height + gap

    fun bounds(area: SplitArea): IntRect {
        val left = (area.left * across).roundToInt()
        val top = (area.top * down).roundToInt()
        val right = ((area.left + area.width) * across).roundToInt() - gap
        val bottom = ((area.top + area.height) * down).roundToInt() - gap
        return IntRect(left, top, maxOf(right, left + 1), maxOf(bottom, top + 1))
    }

    /** The gap that a divider moves. */
    fun grip(seam: Seam): IntRect {
        val box = bounds(seam.area)
        val end = seam.share * length(seam)
        return if (seam.vertical) {
            val y = (seam.area.top * down + end).roundToInt()
            IntRect(box.left, y - gap, box.right, y)
        } else {
            val x = (seam.area.left * across + end).roundToInt()
            IntRect(x - gap, box.top, x, box.bottom)
        }
    }

    /** How far a divider moves in pixels when its share goes from 0 to 1. */
    fun length(seam: Seam) =
        (if (seam.vertical) seam.area.height * down else seam.area.width * across).coerceAtLeast(1f)
}
