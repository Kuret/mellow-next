package app.mellownext.lab

import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.*
import androidx.compose.ui.geometry.*
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.*
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import app.mellownext.core.DropTarget
import app.mellownext.core.Row as Item
import app.mellownext.core.Sidebar
import kotlin.math.roundToInt

// The parent list owns the gesture so that scrolling can move the source
// completely off screen. Only attached, visible children are hit targets.
internal class TabDrag(val space: String, val list: LazyListState) {
    var frame: LayoutCoordinates? = null
    val slots = mutableMapOf<String, Pair<LayoutCoordinates, Boolean>>()
    val maps = mutableMapOf<String, LayoutCoordinates>()
    var picked by mutableStateOf<Item?>(null)
    var batch by mutableStateOf<TabBatch?>(null)
    var moving by mutableStateOf(false)
    var pointer by mutableStateOf(Offset.Zero)
    var target by mutableStateOf<TabPosition?>(null)
    private var children = emptySet<String>()
    private var model: Sidebar? = null
    private var items = emptyMap<String, Item>()
    private var runEnds = emptyMap<String, String>()
    private val size
        get() = frame?.size?.toSize() ?: Size.Zero

    fun end() {
        picked = null
        batch = null
        target = null
        moving = false
        model = null
        items = emptyMap()
        runEnds = emptyMap()
        children = emptySet()
    }

    private fun boxes(): List<TabBox> {
        val root = frame?.takeIf { it.isAttached } ?: return emptyList()
        return slots.mapNotNull { (id, slot) ->
            val (coords, tile) = slot
            if (!coords.isAttached) return@mapNotNull null
            val rect = root.localBoundingBoxOf(coords, clipBounds = false)
            if (rect.bottom <= 0f || rect.top >= size.height) null else TabBox(id, rect, tile)
        }
    }

    fun hit(at: Offset): String? = boxes().firstOrNull { at in it.rect }?.id

    // A visible map occupies a single place in the sidebar. Preserve tree
    // order even when the spatial order of its panes is different.
    fun mapBatch(side: Sidebar, row: Item): TabBatch? {
        if (!row.split) return null
        val tabs = side.rows.sidebarGroups()[row.gridId] ?: return null
        if (maps[tabs.first().id]?.isAttached != true) return null
        return TabBatch(space, tabs.map { it.pick() })
    }

    fun hover(at: Offset, side: Sidebar, density: Float, rtl: Boolean) {
        pointer = at
        val source = picked ?: return
        if (side !== model) {
            model = side
            items = (side.rows.asSequence() + side.essentials.asSequence()).associateBy { it.id }
            runEnds = side.rows.splitRunEnds()
            children = side.descendants(source) + batch?.ids.orEmpty()
        }
        target =
            if (
                side.spaceId == space &&
                    items[source.id]?.positionId == source.positionId &&
                    batch?.tabs?.all { items[it.id]?.positionId == it.positionId } != false
            ) {
                resolve(source, side, at, density, rtl)
            } else null
    }

    // The empty Essentials shortcut normally floats over the top right of
    // the list. Leave the leading maps clear for drops on their right panes.
    fun essentials(density: Float, rtl: Boolean): Rect {
        val target = essentialTarget(size, density, rtl)
        val layout = list.layoutInfo
        var top = 0f
        for (row in layout.visibleItemsInfo) {
            if (row.key !in maps) break
            top = row.offset - layout.viewportStartOffset + row.size + 4f * density
        }
        return if (top + target.height <= size.height) target.translate(0f, top) else target
    }

    private fun resolve(
        source: Item,
        side: Sidebar,
        at: Offset,
        density: Float,
        rtl: Boolean,
    ): TabPosition? {
        val size = size
        if (at !in Rect(Offset.Zero, size)) return null
        if (side.essentials.isEmpty() && !source.folder && !list.canScrollBackward) {
            val rect = essentials(density, rtl)
            if (at in rect) return TabPosition(DropTarget.ESSENTIALS, "", rect, true)
        }
        // The individual cells remain drag sources. For insertion the whole
        // map is a single row, including its gutters and any clipped cells.
        val root = frame?.takeIf { it.isAttached } ?: return null
        for ((first, coordinates) in maps) {
            if (!coordinates.isAttached) continue
            val rect = root.localBoundingBoxOf(coordinates, clipBounds = false)
            if (at !in rect.inflate(1.25f * density)) continue
            val last = runEnds[first] ?: return null
            val anchor = if (at.y < rect.center.y) first else last
            val item = items[anchor] ?: return null
            return tabPosition(source, item, TabBox(anchor, rect), at, children, rtl)
        }
        val visible = boxes()
        val box = visible.firstOrNull { at in it.rect.inflate(1.25f * density) }
        if (box != null) {
            val item = items[box.id] ?: return null
            return tabPosition(source, item, box, at, children, rtl)
        }
        if (!source.folder && side.essentials.size % 4 != 0) {
            val last = visible.firstOrNull { it.id == side.essentials.last().id }
            if (
                last != null &&
                    at.y in last.rect.top..last.rect.bottom &&
                    (if (rtl) at.x < last.rect.left else at.x > last.rect.right)
            ) {
                return TabPosition(DropTarget.ESSENTIALS, "", last.rect, true)
            }
        }
        if (!list.canScrollForward) {
            // The local recovery section is not a shared drop destination.
            val layout = list.layoutInfo
            if (
                layout.visibleItemsInfo.any {
                    (it.key == "recovered" || it.key.toString().startsWith("saved-")) &&
                        at.y >= it.offset - layout.viewportStartOffset
                }
            )
                return null
            val bottom = visible.maxOfOrNull { it.rect.bottom } ?: 0f
            if (at.y >= bottom)
                return TabPosition(
                    DropTarget.SPACE,
                    space,
                    Rect(0f, bottom, size.width, bottom + 1f),
                )
        }
        return null
    }
}

@Composable
internal fun Modifier.mapDropSlot(drag: TabDrag, first: String): Modifier {
    DisposableEffect(drag, first) { onDispose { drag.maps.remove(first) } }
    return onGloballyPositioned { drag.maps[first] = it }
}

@Composable
internal fun Modifier.dragSlot(
    drag: TabDrag,
    state: BrowserState,
    item: Item,
    tile: Boolean = false,
): Modifier {
    val id = item.id
    DisposableEffect(drag, id) { onDispose { drag.slots.remove(id) } }
    return this.onGloballyPositioned { drag.slots[id] = it to tile }
        .alpha(if (drag.picked?.id == id || drag.batch?.ids?.contains(id) == true) .46f else 1f)
        .semantics {
            customActions =
                listOf(
                    CustomAccessibilityAction("Move to…") {
                        state.show(Card.Move, id)
                        true
                    }
                )
            onLongClick(if (item.folder) "Folder options" else "Tab options") {
                state.show(Card.Tab, id)
                true
            }
        }
}

@Composable
internal fun Modifier.dragList(drag: TabDrag, state: BrowserState): Modifier {
    val feedback = LocalHapticFeedback.current
    val rtl = LocalLayoutDirection.current == LayoutDirection.Rtl
    val density = LocalDensity.current.density
    return this.onGloballyPositioned { drag.frame = it }
        .pointerInput(drag, rtl, density) {
            awaitEachGesture {
                val down = awaitFirstDown(requireUnconsumed = false)
                if (state.side.spaceId != drag.space || state.side.locked) return@awaitEachGesture
                val id = drag.hit(down.position) ?: return@awaitEachGesture
                val held = awaitLongPressOrCancellation(down.id) ?: return@awaitEachGesture
                if (drag.hit(held.position) != id || state.sheet != null) return@awaitEachGesture
                val side = state.side
                if (side.spaceId != drag.space || side.locked) return@awaitEachGesture
                val row = side.item(id) ?: return@awaitEachGesture
                val pick = side.pick(row)
                feedback.performHapticFeedback(HapticFeedbackType.LongPress)
                drag.picked = row
                val selection =
                    if (id in state.selection.ids) state.selection.snapshot(side) else null
                drag.batch = selection ?: drag.mapBatch(side, row)
                drag.pointer = held.position
                if (!row.folder)
                    state.paneDrag.start(
                        state,
                        // Dropping on a page still acts on the pane we picked up.
                        selection ?: TabBatch(drag.space, listOf(pick)),
                    )
                try {
                    while (true) {
                        // Handle up before the child click handler or the Space pager.
                        val event = awaitPointerEvent(PointerEventPass.Initial)
                        val point = event.changes.singleOrNull() ?: break
                        if (
                            point.id != held.id ||
                                point.isConsumed ||
                                state.side.spaceId != drag.space ||
                                state.sheet != null ||
                                state.side.locked
                        )
                            break
                        if (
                            (point.position - held.position).getDistance() >
                                viewConfiguration.touchSlop
                        )
                            drag.moving = true
                        if (drag.moving) {
                            val frame = drag.frame?.takeIf { it.isAttached } ?: break
                            val margin = if (state.docked) 0f else 10f * density
                            val edge =
                                if (state.prefs.rightSide != rtl) point.position.x < -margin
                                else point.position.x > frame.size.width + margin
                            if (
                                state.paneDrag.hover(state, frame.localToRoot(point.position), edge)
                            )
                                drag.target = null
                            else drag.hover(point.position, state.side, density, rtl)
                        }
                        point.consume()
                        if (!point.pressed) {
                            if (drag.moving) {
                                if (state.paneDrag.engaged) state.paneDrag.release(state)
                                else
                                    drag.target?.let {
                                        val group = drag.batch
                                        if (group != null)
                                            state.place(group, it.placement, it.anchor)
                                        else state.place(pick, drag.space, it.placement, it.anchor)
                                    }
                            } else if (state.side.item(id) != null) state.show(Card.Tab, id)
                            break
                        }
                    }
                } finally {
                    state.paneDrag.end()
                    drag.end()
                }
            }
        }
}

@Composable
internal fun BoxScope.DragGuide(drag: TabDrag, state: BrowserState) {
    val held = drag.picked ?: return
    if (!drag.moving || state.paneDrag.engaged) return
    val p = LocalShades.current
    val rtl = LocalLayoutDirection.current == LayoutDirection.Rtl
    val density = LocalDensity.current.density
    val size = drag.frame?.size?.toSize() ?: return
    val pointer = drag.pointer
    val speed = if (pointer.x in 0f..size.width) edgeSpeed(pointer.y, size.height, density) else 0f
    LaunchedEffect(drag, held.id, speed, state.side) {
        drag.hover(drag.pointer, state.side, density, rtl)
        if (speed == 0f) return@LaunchedEffect
        var last = withFrameNanos { it }
        while (true) {
            val now = withFrameNanos { it }
            val delta = speed * (now - last).coerceIn(0L, 50_000_000L) / 1_000_000_000f
            last = now
            val scroll = drag.list.scrollBy(delta)
            drag.hover(drag.pointer, state.side, density, rtl)
            if (scroll == 0f) break
        }
    }
    val target = drag.target
    if (!held.folder && state.side.essentials.isEmpty() && !drag.list.canScrollBackward) {
        val rect = drag.essentials(density, rtl)
        Box(
            Modifier.align(Alignment.TopEnd)
                .offset { IntOffset(0, rect.top.roundToInt()) }
                .width(with(LocalDensity.current) { rect.width.toDp() })
                .height(38.dp)
                .background(
                    if (target?.placement == DropTarget.ESSENTIALS) p.accent else p.panel,
                    RoundedCornerShape(11.dp),
                ),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                "Essentials",
                color = if (target?.placement == DropTarget.ESSENTIALS) p.panel else p.ink,
                fontSize = 13.sp,
            )
        }
    }
    Canvas(Modifier.matchParentSize()) {
        val slot = target ?: return@Canvas
        val box = slot.rect
        val before = slot.placement == DropTarget.BEFORE
        val width = 2.dp.toPx()
        if (slot.placement == DropTarget.INSIDE) {
            drawRoundRect(
                p.accent.copy(alpha = .1f),
                box.topLeft,
                box.size,
                CornerRadius(12.dp.toPx()),
            )
            drawRoundRect(
                p.accent,
                box.topLeft,
                box.size,
                CornerRadius(12.dp.toPx()),
                style = Stroke(width),
            )
        } else if (slot.tile) {
            val x = if (before != rtl) box.left else box.right
            drawLine(p.accent, Offset(x, box.top), Offset(x, box.bottom), width)
        } else {
            val y = if (before) box.top else box.bottom
            val left = 6.dp.toPx()
            drawLine(p.accent, Offset(left, y), Offset(size.width - left, y), width)
            drawCircle(p.accent, 3.dp.toPx(), Offset(left, y))
        }
    }
    val width = minOf(size.width - 12f * density, 207f * density)
    val x = (pointer.x - width * .5f).coerceIn(0f, (size.width - width).coerceAtLeast(0f))
    val y = if (pointer.y > 85f * density) pointer.y - 78f * density else pointer.y + 32f * density
    val shape = RoundedCornerShape(13.dp)
    Row(
        Modifier.absoluteOffset { IntOffset(x.roundToInt(), y.roundToInt()) }
            .width(with(LocalDensity.current) { width.coerceAtLeast(1f).toDp() })
            .height(44.dp)
            .shadow(9.dp, shape)
            .background(p.panel, shape)
            .border(1.dp, p.edge, shape)
            .padding(horizontal = 11.dp),
        horizontalArrangement = Arrangement.spacedBy(9.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (held.folder) Glyph(R.drawable.ic_folder, size = 19.dp, color = p.sub)
        else SiteSymbol(held.host)
        Text(
            drag.batch?.let { "${it.tabs.size} selected" } ?: held.title,
            color = p.ink,
            fontSize = 14.sp,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}
