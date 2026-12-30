package app.mellownext.lab

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.*
import androidx.compose.ui.AbsoluteAlignment
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.unit.dp
import app.mellownext.core.SplitEdge
import app.mellownext.core.TabPick
import app.mellownext.core.splitEdge

internal data class PaneTarget(val tab: TabPick, val edge: SplitEdge)

/**
 * Keep the overlay in the view tree while it gives up its space to the page. Removing the sidebar
 * mid-drag would cancel the original pointer stream.
 */
internal class PaneDrag {
    val slots = mutableMapOf<Any, Pair<String, LayoutCoordinates>>()
    var engaged by mutableStateOf(false)
        private set

    var target by mutableStateOf<PaneTarget?>(null)
        private set

    private var held: TabBatch? = null
    private var revision: String? = null
    private var panes = emptyMap<String, TabPick>()

    fun start(state: BrowserState, batch: TabBatch) {
        end()
        val grid = state.layout?.gridId
        if (
            state.fullscreen != null ||
                state.side.essentials.any { it.id in batch.ids } ||
                state.side.rows.any { it.id in batch.ids && it.split && it.gridId != grid }
        )
            return
        panes =
            state.panes
                .mapNotNull { id ->
                    state.side.rows
                        .firstOrNull { it.id == id && !it.folder }
                        ?.let { id to it.pick() }
                }
                .toMap()
        if (panes.isEmpty()) return
        revision = state.layout?.revision
        held = batch
    }

    fun end() {
        target = null
        engaged = false
        held = null
        revision = null
        panes = emptyMap()
    }

    fun hover(state: BrowserState, point: Offset, overEdge: Boolean): Boolean {
        val batch = held ?: return false
        if (state.docked || !engaged) engaged = overEdge
        target = null
        if (
            !engaged ||
                state.fullscreen != null ||
                state.layout?.revision != revision ||
                !batch.current(state.side)
        )
            return engaged
        for ((id, coords) in slots.values) {
            val tab = panes[id] ?: continue
            if (
                !coords.isAttached || id !in state.panes || (id in batch.ids && batch.ids.size == 1)
            )
                continue
            if (state.side.item(id)?.positionId != tab.positionId) continue
            val rect = coords.boundsInRoot()
            if (point !in rect) continue
            val edge =
                splitEdge((point.x - rect.left) / rect.width, (point.y - rect.top) / rect.height)
                    ?: continue
            target = PaneTarget(tab, edge)
            break
        }
        return true
    }

    fun release(state: BrowserState) {
        val batch = held ?: return
        val pane = target ?: return
        val prior = revision
        val active = state.selected
        val added = batch.tabs.first { it.id != pane.tab.id }.id
        state.editTabs(
            batch.space,
            { splitAt(batch.space, batch.tabs, pane.tab, prior, pane.edge) },
        ) {
            if (state.foreground && state.selected == active)
                state.select(if (state.wide) pane.tab.id else added)
        }
    }
}

@Composable
internal fun Modifier.splitRegion(state: BrowserState, id: String): Modifier {
    val drag = state.paneDrag
    val token = remember(drag, id) { Any() }
    DisposableEffect(drag, token) { onDispose { drag.slots.remove(token) } }
    return onGloballyPositioned { drag.slots[token] = id to it }
}

@Composable
internal fun BoxScope.SplitGuide(state: BrowserState, id: String) {
    val edge = state.paneDrag.target?.takeIf { it.tab.id == id }?.edge ?: return
    val alignment =
        when (edge) {
            SplitEdge.LEFT -> AbsoluteAlignment.CenterLeft
            SplitEdge.RIGHT -> AbsoluteAlignment.CenterRight
            SplitEdge.TOP -> Alignment.TopCenter
            SplitEdge.BOTTOM -> Alignment.BottomCenter
        }
    val shape = RoundedCornerShape(13.dp)
    val color = LocalShades.current.accent
    val size =
        if (edge == SplitEdge.LEFT || edge == SplitEdge.RIGHT)
            Modifier.fillMaxHeight().fillMaxWidth(.5f)
        else Modifier.fillMaxWidth().fillMaxHeight(.5f)
    Box(
        size
            .align(alignment)
            .padding(4.dp)
            .background(color.copy(alpha = .24f), shape)
            .border(1.dp, Color.White.copy(alpha = .78f), shape)
            .padding(1.dp)
            .border(2.dp, color, shape)
    )
}
