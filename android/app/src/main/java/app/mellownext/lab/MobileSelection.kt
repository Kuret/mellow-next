package app.mellownext.lab

import androidx.compose.runtime.*
import app.mellownext.core.DropTarget
import app.mellownext.core.Row
import app.mellownext.core.Sidebar
import app.mellownext.core.TabPick

internal fun Row.pick() =
    TabPick(id, positionId, if (gridId.isEmpty()) emptyList() else listOf(gridId))

internal fun Sidebar.pick(item: Row): TabPick {
    if (!item.folder) return item.pick()
    val start = rows.indexOfFirst { it.id == item.id }
    if (start < 0) return TabPick(item.id, item.positionId, emptyList())
    val depth = rows[start].depth
    val grids = linkedSetOf<String>()
    for (i in start + 1 until rows.size) {
        val row = rows[i]
        if (row.depth <= depth) break
        if (row.gridId.isNotEmpty()) grids += row.gridId
    }
    return TabPick(item.id, item.positionId, grids.toList())
}

internal data class TabBatch(val space: String, val tabs: List<TabPick>) {
    val ids = tabs.mapTo(mutableSetOf()) { it.id }

    fun current(side: Sidebar): Boolean {
        if (space != side.spaceId || side.locked) return false
        val now = (side.essentials + side.rows).filter { it.id in ids && !it.folder }
        return now.size == tabs.size &&
            tabs.indices.all {
                now[it].id == tabs[it].id && now[it].positionId == tabs[it].positionId
            }
    }
}

internal class TabSelection {
    var ids by mutableStateOf(emptySet<String>())
        private set

    val enabled
        get() = ids.isNotEmpty()

    fun clear() {
        ids = emptySet()
    }

    fun toggle(id: String) {
        ids = if (id in ids) ids - id else ids + id
    }

    fun prune(side: Sidebar, folded: Set<String>) {
        if (!enabled) return
        val visible = side.essentials + side.visibleRows(folded)
        ids = visible.filter { it.id in ids && !it.folder }.mapTo(mutableSetOf()) { it.id }
    }

    fun snapshot(side: Sidebar): TabBatch? {
        if (side.locked || !enabled) return null
        val picks =
            (side.essentials + side.rows).filter { it.id in ids && !it.folder }.map { it.pick() }
        return if (picks.size == ids.size) TabBatch(side.spaceId, picks) else null
    }
}

internal fun BrowserState.toggleMark(id: String) {
    if (side.item(id)?.folder != false || side.locked) return
    dismiss()
    selection.toggle(id)
    if (!docked) revealing = true
}

internal fun BrowserState.tapTab(id: String) {
    if (selection.enabled) toggleMark(id) else select(id)
}

internal fun BrowserState.showSelection() {
    val batch = selection.snapshot(side) ?: return
    if (!reviewing) sheet = Sheet(Card.Selected, batch.tabs.first().id, batch = batch)
}

@Composable
internal fun SelectedActions(state: BrowserState, batch: TabBatch) {
    val count = batch.tabs.size
    val side = state.side
    if (count >= 2 && side.essentials.none { it.id in batch.ids }) {
        Option(R.drawable.ic_columns_2, "Split side by side") { state.splitSelected(batch, false) }
        Option(R.drawable.ic_rows_2, "Split top and bottom") { state.splitSelected(batch, true) }
    }
    Option(R.drawable.ic_folder_plus, "New folder with selection…") {
        val parent =
            side.rows
                .filter { it.id in batch.ids }
                .takeIf { it.size == count }
                ?.map { it.parentId }
                ?.distinct()
                ?.singleOrNull()
                .orEmpty()
        state.sheet = Sheet(Card.NewFolder, parent, batch = batch)
    }
    Option(R.drawable.ic_folder_input, "Add to folder…") {
        state.sheet = Sheet(Card.Position, batch.tabs.first().id, batch = batch)
    }
    Option(R.drawable.ic_arrow_down, "Choose position…") {
        val source = batch.tabs.first().id
        state.sheet = Sheet(Card.Position, source, batch = batch, placement = DropTarget.BEFORE)
    }
    Option(R.drawable.ic_x, "Clear selection") {
        state.selection.clear()
        state.dismiss()
    }
    if (count > 1) {
        Option(R.drawable.ic_x, "Close selected tabs…", danger = true) {
            state.reviewSelection(batch)
        }
    }
}
