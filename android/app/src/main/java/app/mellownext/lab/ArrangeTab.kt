package app.mellownext.lab

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.mellownext.core.DropTarget
import app.mellownext.core.Row as Item
import app.mellownext.core.Sidebar
import app.mellownext.core.TabPick

internal class ArrangeTab(
    val source: Item,
    val pick: TabPick,
    val space: String,
    val batch: TabBatch? = null,
    initial: DropTarget? = null,
) {
    var placement by
        mutableStateOf(initial ?: if (batch != null) DropTarget.INSIDE else DropTarget.BEFORE)

    fun current(side: Sidebar) =
        !side.locked &&
            side.spaceId == space &&
            side.item(source.id)?.positionId == source.positionId &&
            batch?.current(side) != false

    fun emptyMessage(side: Sidebar, query: String) =
        when {
            !current(side) -> "This tab or folder moved or closed. Select it again to move it."
            query.isNotBlank() -> "No matches"
            placement == DropTarget.INSIDE -> "No other folders in this Space"
            else -> "No other tabs or folders in this Space"
        }

    fun choices(state: BrowserState, side: Sidebar, raw: String): List<Suggestion> {
        if (!current(side)) return emptyList()
        val excluded = side.descendants(source)
        val query = raw.trim()
        val mode = placement
        val rows = side.rows
        val parents = rows.filter { it.folder }.associate { it.id to it.title }
        return buildList {
            fun addRow(row: Item, location: String) {
                if (
                    row.id == source.id ||
                        batch?.ids?.contains(row.id) == true ||
                        row.id in excluded ||
                        (mode == DropTarget.INSIDE && !row.folder)
                )
                    return
                if (
                    query.isNotEmpty() &&
                        !row.title.contains(query, true) &&
                        !row.url.contains(query, true) &&
                        !location.contains(query, true)
                )
                    return
                val detail = if (row.host.isEmpty()) location else location + " · " + row.host
                add(
                    Suggestion(
                        row.title,
                        detail,
                        if (row.folder) R.drawable.ic_folder else R.drawable.ic_globe,
                        host = row.host,
                        key = "position:${row.id}",
                    ) {
                        if (batch == null) state.place(pick, space, mode, row.id)
                        else state.place(batch, mode, row.id)
                    }
                )
            }
            if (!source.folder && mode != DropTarget.INSIDE)
                side.essentials.forEach { addRow(it, "Essentials") }
            rows.forEach { addRow(it, parents[it.parentId] ?: side.spaceName) }
        }
    }
}

@Composable
internal fun PlacementBar(arrange: ArrangeTab) {
    Text(
        if (arrange.batch != null) "${arrange.batch.tabs.size} selected"
        else "Move " + arrange.source.title,
        Modifier.padding(horizontal = 12.dp),
        fontSize = 13.sp,
        color = LocalShades.current.sub,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
    )
    Row(Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 5.dp)) {
        FilterChoice("Before", arrange.placement == DropTarget.BEFORE) {
            arrange.placement = DropTarget.BEFORE
        }
        FilterChoice("After", arrange.placement == DropTarget.AFTER) {
            arrange.placement = DropTarget.AFTER
        }
        FilterChoice("Inside folder", arrange.placement == DropTarget.INSIDE) {
            arrange.placement = DropTarget.INSIDE
        }
    }
}
