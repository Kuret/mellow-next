package app.mellownext.lab

import app.mellownext.core.Row

// The live engine belongs to this device. A remote default or override can
// change the label without reloading the current page or losing form input.
internal data class LoadedPane(
    val id: String,
    val chromium: Boolean,
    val navigationId: String = "",
    val localCopy: Boolean = false,
)

internal fun reconcilePanes(
    loaded: List<LoadedPane>,
    rows: List<Row>,
    edited: (String) -> Boolean = { false },
): List<LoadedPane> {
    val byId = rows.associateBy { it.id }
    val live = loaded.mapNotNull { pane ->
        val row = byId[pane.id]
        when {
            pane.localCopy -> pane
            row != null && (pane.navigationId.isEmpty() || row.navigationId == pane.navigationId) ->
                pane
            edited(pane.id) -> pane.copy(localCopy = true)
            else -> null
        }
    }
    return if (live.isSharedSplit(rows)) live.sortedBy { byId.getValue(it.id).paneIndex } else live
}

internal fun List<LoadedPane>.isSharedSplit(rows: List<Row>): Boolean {
    if (size != 2 || any { it.localCopy }) return false
    val grid = rows.firstOrNull { it.id == first().id }?.gridId
    return !grid.isNullOrEmpty() && rows.any { it.id == last().id && it.gridId == grid }
}
