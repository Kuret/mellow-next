package app.mellownext.lab

import app.mellownext.core.Row

// The live engine belongs to this device. A remote default or override can
// change the label without reloading the current page or losing form input.
internal data class LoadedPane(val id: String, val chromium: Boolean)

internal fun reconcilePanes(loaded: List<LoadedPane>, rows: List<Row>): List<LoadedPane> {
    val byId = rows.associateBy { it.id }
    val live = loaded.filter { byId.containsKey(it.id) }
    return if (live.isSharedSplit(rows)) live.sortedBy { byId.getValue(it.id).paneIndex } else live
}

internal fun List<LoadedPane>.isSharedSplit(rows: List<Row>): Boolean {
    if (size != 2) return false
    val grid = rows.firstOrNull { it.id == first().id }?.gridId
    return !grid.isNullOrEmpty() && rows.any { it.id == last().id && it.gridId == grid }
}
