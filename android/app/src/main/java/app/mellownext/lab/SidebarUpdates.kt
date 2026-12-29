package app.mellownext.lab

import app.mellownext.core.Session
import app.mellownext.core.Sidebar

// The cursor and rows always travel together. Reuse an immutable slice
// only after the core confirms its node, ancestors and layout still match.
internal fun Session.readSidebar(space: String, previous: Sidebar? = null): Sidebar {
    val patch = workspacePatch(space, previous?.cursor.orEmpty())
    val next = patch.fresh
    if (patch.runs.isEmpty()) return next
    val old = checkNotNull(previous).rows
    val one = patch.runs.singleOrNull()
    if (
        one != null &&
            one.start == 0u &&
            one.previous == 0u &&
            one.count.toInt() == old.size &&
            next.rows.isEmpty()
    ) {
        return next.copy(rows = old)
    }
    val rows =
        buildList(next.rows.size + patch.runs.sumOf { it.count.toInt() }) {
            var offset = 0
            for (run in patch.runs) {
                val end = offset + run.start.toInt() - size
                addAll(next.rows.subList(offset, end))
                offset = end
                val start = run.previous.toInt()
                addAll(old.subList(start, start + run.count.toInt()))
            }
            addAll(next.rows.subList(offset, next.rows.size))
        }
    return next.copy(rows = rows)
}
