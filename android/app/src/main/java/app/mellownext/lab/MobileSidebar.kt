package app.mellownext.lab

import android.graphics.Bitmap
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.AbsoluteAlignment
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.mellownext.core.Row as Item
import app.mellownext.core.Sidebar
import app.mellownext.core.SpaceChoice
import app.mellownext.core.SpaceKind

private val hues = listOf(0x4460a2, 0xa54a6a, 0x80622f, 0x35736b, 0x7648a2, 0x396b91)
private val emblems =
    listOf(
        R.drawable.ic_house,
        R.drawable.ic_compass,
        R.drawable.ic_briefcase_business,
        R.drawable.ic_mountain,
        R.drawable.ic_coffee,
        R.drawable.ic_book_open,
    )

internal fun marker(index: Int) = emblems[index.mod(emblems.size)]

internal fun SpaceChoice.markerAt(index: Int) =
    when (kind) {
        SpaceKind.ORDINARY -> marker(index)
        SpaceKind.ISOLATED -> R.drawable.ic_box
        SpaceKind.PROTECTED -> R.drawable.ic_lock
    }

internal fun BrowserState.visibleSpaces(): List<SpaceChoice> =
    window?.spaces() ?: side.spaces.map { SpaceChoice(it.id, it.name, SpaceKind.ORDINARY) }

internal fun BrowserState.activeSpaceId() = sitePartition?.id ?: side.spaceId

internal fun BrowserState.chooseVisible(space: SpaceChoice): Boolean {
    val host = window
    if (host != null) return host.choose(this, space)
    if (space.kind != SpaceKind.ORDINARY || side.locked || reviewing) return false
    changeSpace(space.id)
    return side.spaceId == space.id
}

// A row in the incoming page can receive a tap or an accessibility action
// before the pager settles. Enter its ordinary Space before using the row.
private inline fun BrowserState.onSidebarRow(space: String, action: BrowserState.() -> Unit) {
    if (side.locked || reviewing || window?.let { it.current !== this } == true) return
    if (side.spaceId != space) {
        if (separate) return
        val next = visibleSpaces().firstOrNull { it.kind == SpaceKind.ORDINARY && it.id == space }
        if (next == null || !chooseVisible(next) || side.spaceId != space) return
    }
    action()
}

@Composable
internal fun spaceTint(index: Int): Color {
    val p = LocalShades.current
    val color = Color(0xff000000L + hues[index.mod(hues.size)])
    return if (p.dark) androidx.compose.ui.graphics.lerp(color, Color.White, .53f) else color
}

@Composable
internal fun SiteSymbol(
    host: String,
    tab: MobileTab? = null,
    large: Boolean = false,
    saved: Bitmap? = null,
) {
    val p = LocalShades.current
    val icon = tab?.icon ?: saved
    val size = if (large) 26.dp else 21.dp
    if (tab?.muted == true && tab.driver?.canMute == true) {
        Glyph(R.drawable.ic_volume_x, "Muted", size, p.accent)
    } else if (icon != null && !icon.isRecycled) {
        Image(icon.asImageBitmap(), null, Modifier.size(size).clip(RoundedCornerShape(5.dp)))
    } else if (host.isBlank()) {
        Glyph(R.drawable.ic_globe, size = size, color = p.quiet)
    } else {
        val tint = spaceTint(host.hashCode())
        Box(
            Modifier.size(size)
                .background(
                    tint.copy(alpha = if (p.dark) .20f else .12f),
                    RoundedCornerShape(if (large) 8.dp else 6.dp),
                ),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                host.removePrefix("www.").take(1).uppercase(),
                fontWeight = FontWeight.SemiBold,
                fontSize = if (large) 15.sp else 12.sp,
                color = tint,
            )
        }
    }
}

@Composable
private fun Tile(state: BrowserState, item: Item, modifier: Modifier, drag: TabDrag) {
    val p = LocalShades.current
    val multi = state.selection.enabled
    val marked = item.id in state.selection.ids
    val active = marked || (!multi && item.id == state.selected)
    val shape = RoundedCornerShape(13.dp)
    Box(
        modifier
            .height(55.dp)
            .clip(shape)
            .background(if (active) p.active else p.field)
            .border(1.dp, if (active) p.accent.copy(alpha = .6f) else p.edge, shape)
            .semantics {
                contentDescription = item.title
                if (multi) toggleableState = if (marked) ToggleableState.On else ToggleableState.Off
                else selected = active
            }
            .dragSlot(drag, state, item, true)
            .clickable(role = if (multi) Role.Checkbox else Role.Button) {
                state.onSidebarRow(drag.space) { tapTab(item.id) }
            },
        contentAlignment = Alignment.Center,
    ) {
        if (marked) Glyph(R.drawable.ic_check, size = 20.dp, color = p.accent)
        else SiteSymbol(item.host, state.tabs[item.id], true, state.savedIcon(item))
    }
}

private fun Modifier.treeLines(depth: Int, color: Color) = drawBehind {
    repeat(depth) { level ->
        val x = (18 + level * 14).dp.toPx()
        drawLine(color, Offset(x, 0f), Offset(x, size.height), 1.dp.toPx())
    }
}

@Composable
private fun TabRow(
    state: BrowserState,
    id: String,
    row: Item?,
    drag: TabDrag,
    modifier: Modifier = Modifier,
    cellWidth: Dp? = null,
) {
    val p = LocalShades.current
    val page = state.tabs[id]
    val marked = id in state.selection.ids
    val active = marked || (!state.selection.enabled && state.selected == id)
    val title = row?.title ?: page?.title ?: return
    val folder = row?.folder == true
    val folded = id in state.folded
    val multi = state.selection.enabled && row != null && !folder
    val cell = cellWidth != null
    val iconOnly = cellWidth != null && cellWidth < 76.dp
    val depth = if (cell) 0 else row?.depth?.toInt()?.coerceAtMost(5) ?: 0
    val shape = RoundedCornerShape(if (cell) 9.dp else 12.dp)
    Row(
        modifier.fillMaxWidth()
            .heightIn(min = 48.dp)
            .clip(shape)
            .background(if (active) p.active else Color.Transparent)
            .then(
                if (marked || cell && active) Modifier.border(1.dp, p.accent, shape) else Modifier
            )
            .semantics {
                if (cell && !multi) stateDescription = "Split"
                if (iconOnly) contentDescription = title
                when {
                    folder ->
                        if (folded)
                            expand {
                                state.onSidebarRow(drag.space) { this.collapse(id) }
                                true
                            }
                        else
                            collapse {
                                state.onSidebarRow(drag.space) { this.collapse(id) }
                                true
                            }
                    multi ->
                        toggleableState = if (marked) ToggleableState.On else ToggleableState.Off
                    else -> selected = active
                }
            }
            .then(
                if (row != null)
                    Modifier.dragSlot(drag, state, row)
                        .clickable(
                            role = if (multi) Role.Checkbox else Role.Button,
                            onClickLabel =
                                if (folder) (if (folded) "Expand" else "Collapse") else null,
                        ) {
                            state.onSidebarRow(drag.space) {
                                if (folder) collapse(id) else tapTab(id)
                            }
                        }
                else
                    Modifier.combinedClickable(
                        role = Role.Button,
                        onClick = { state.onSidebarRow(drag.space) { select(id) } },
                        onLongClick = { state.onSidebarRow(drag.space) { show(Card.Tab, id) } },
                        onLongClickLabel = "Tab options",
                    )
            )
            .treeLines(depth, p.line)
            .padding(start = if (cell) 0.dp else (12 + depth * 14).dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (iconOnly) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                if (marked) Glyph(R.drawable.ic_check, color = p.accent)
                else if (row != null) SiteSymbol(row.host, page, saved = state.savedIcon(row))
            }
            return@Row
        }
        if (cell) Spacer(Modifier.width(7.dp))
        if (folder)
            Glyph(
                if (folded) R.drawable.ic_folder else R.drawable.ic_folder_open,
                size = 21.dp,
                color = p.sub,
            )
        else SiteSymbol(row?.host ?: page?.host.orEmpty(), page, saved = row?.let(state::savedIcon))
        Spacer(Modifier.width(if (cell) 6.dp else 11.dp))
        Column(Modifier.weight(1f).padding(vertical = 4.dp)) {
            Text(
                title,
                fontSize = if (cell) 13.sp else 15.sp,
                lineHeight = 19.sp,
                color = if (active || folder) p.ink else p.sub,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                fontWeight = if (active || folder) FontWeight.Medium else FontWeight.Normal,
            )
            if (page?.recovered == true)
                Text("Only on this device", fontSize = 12.sp, lineHeight = 16.sp, color = p.quiet)
            else if (
                row?.split == true &&
                    page != null &&
                    id in state.panes &&
                    state.panes.mapNotNull { state.tabs[it]?.engine }.any { it != page.engine }
            )
                Text(
                    page.engine.name,
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    color = p.quiet,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
        }
        if (row?.split == true && !cell) {
            Spacer(Modifier.width(4.dp))
            Glyph(
                if (row.vertical) R.drawable.ic_rows_2 else R.drawable.ic_columns_2,
                "Split",
                16.dp,
                p.quiet,
            )
        }
        if (cellWidth != null && cellWidth < 156.dp) {
            if (marked) Glyph(R.drawable.ic_check, size = 16.dp, color = p.accent)
            Spacer(Modifier.width(6.dp))
        } else if (folder) {
            Box(Modifier.size(44.dp), contentAlignment = Alignment.Center) {
                Glyph(
                    if (folded) R.drawable.ic_chevron_right else R.drawable.ic_chevron_down,
                    size = 17.dp,
                )
            }
        } else if (state.selection.enabled) {
            Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                if (marked) Glyph(R.drawable.ic_check, size = 19.dp, color = p.accent)
            }
        } else if (active) {
            Tool(R.drawable.ic_x, "Close tab", size = 18.dp) { state.closeTab(id) }
        } else Spacer(Modifier.width(if (row?.split == true && !cell) 48.dp else 12.dp))
    }
}

@Composable
private fun SplitMap(state: BrowserState, side: Sidebar, tabs: List<Item>, drag: TabDrag) {
    val p = LocalShades.current
    val first = tabs.first()
    val depth = first.depth.toInt().coerceAtMost(5)
    val indent = if (depth == 0) 0.dp else (12 + depth * 14).dp
    // Read inactive grids only when the lazy list actually needs them.
    val grid =
        state.layout?.takeIf { it.gridId == first.gridId }
            ?: remember(state.core, first.id, side.cursor, side.sequence) {
                state.core.layout(first.id)
            }
    val density = LocalDensity.current
    val inset = 1.dp
    // Round padding separately, just as Compose does at fractional densities.
    val minimum = with(density) { 48.dp.roundToPx() + 2 * inset.roundToPx() }
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val width = constraints.maxWidth - with(density) { indent.roundToPx() }
        val cells = remember(tabs, grid, width, minimum) {
            if (width < minimum) null else grid?.sidebarMap(tabs, width, minimum)
        }
        if (cells == null) {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                for (row in tabs) key(row.id) { TabRow(state, row.id, row, drag) }
            }
            return@BoxWithConstraints
        }
        val height = with(density) { cells.values.maxOf { it.bottom }.toDp() }
        Box(
            Modifier.fillMaxWidth()
                .height(height)
                .mapDropSlot(drag, first.id)
                .treeLines(depth, p.line)
                .padding(start = indent)
                .background(
                    if (state.selected in cells) p.line else p.field,
                    RoundedCornerShape(10.dp),
                ),
            contentAlignment = AbsoluteAlignment.TopLeft,
        ) {
            for (row in tabs) key(row.id) {
                val rect = cells.getValue(row.id)
                val w = with(density) { rect.width.toDp() }
                val h = with(density) { rect.height.toDp() }
                TabRow(
                    state,
                    row.id,
                    row,
                    drag,
                    Modifier.absoluteOffset { IntOffset(rect.left, rect.top) }
                        .size(w, h)
                        .padding(inset),
                    w,
                )
            }
        }
    }
}

@Composable
private fun Tree(state: BrowserState, side: Sidebar, modifier: Modifier) {
    val p = LocalShades.current
    val visible = remember(side.rows, state.folded) { side.visibleRows(state.folded) }
    val groups = remember(visible) { visible.sidebarGroups() }
    val rows = remember(visible) {
        if (groups.isEmpty()) visible
        else visible.filter { row -> (groups[row.gridId]?.first() ?: row) == row }
    }
    val recovered = state.recoveredIn(side.spaceId)
    val list = rememberLazyListState()
    val drag = remember(side.spaceId, list) { TabDrag(side.spaceId, list) }
    Box(modifier.dragList(drag, state)) {
        LazyColumn(
            Modifier.fillMaxSize(),
            state = list,
            verticalArrangement = Arrangement.spacedBy(2.dp),
            contentPadding = PaddingValues(vertical = 4.dp),
        ) {
            if (side.essentials.isNotEmpty()) {
                items((side.essentials.size + 3) / 4, key = { "tiles-$it" }) { index ->
                    val group =
                        side.essentials.subList(
                            index * 4,
                            minOf(side.essentials.size, index * 4 + 4),
                        )
                    Row(
                        Modifier.fillMaxWidth().padding(bottom = 5.dp),
                        horizontalArrangement = Arrangement.spacedBy(7.dp),
                    ) {
                        group.forEach { item ->
                            key(item.id) { Tile(state, item, Modifier.weight(1f), drag) }
                        }
                        repeat(4 - group.size) { Spacer(Modifier.weight(1f)) }
                    }
                }
                item("separator") {
                    HorizontalDivider(Modifier.padding(vertical = 5.dp), color = p.line)
                }
            }
            items(rows, key = { it.id }) { row ->
                val group = groups[row.gridId]
                if (group == null) TabRow(state, row.id, row, drag)
                else SplitMap(state, side, group, drag)
            }
            if (recovered.isNotEmpty()) {
                item("recovered") {
                    Text(
                        "Recovered",
                        Modifier.padding(start = 12.dp, top = 14.dp, bottom = 3.dp),
                        color = p.quiet,
                        fontSize = 13.sp,
                    )
                }
                items(recovered, key = { it }) { TabRow(state, it, null, drag) }
            }
            if (rows.isEmpty() && recovered.isEmpty()) {
                item("empty") {
                    Column(
                        Modifier.fillMaxWidth().padding(horizontal = 18.dp, vertical = 52.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        Glyph(R.drawable.ic_layers, size = 29.dp, color = p.quiet)
                        Spacer(Modifier.height(12.dp))
                        Text("No tabs or folders in the list", fontSize = 15.sp, color = p.sub)
                    }
                }
            }
        }
        DragGuide(drag, state)
    }
}

@Composable
private fun Address(state: BrowserState) {
    val p = LocalShades.current
    val context = LocalContext.current
    val entry = state.row
    val tab = state.current
    val host = tab?.host ?: entry?.host
    val url = tab?.url ?: entry?.url
    val shape = RoundedCornerShape(15.dp)
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = 50.dp)
            .clip(shape)
            .background(p.field)
            .border(1.dp, p.edge, shape),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (host == null)
            Box(Modifier.width(44.dp), contentAlignment = Alignment.Center) {
                Glyph(R.drawable.ic_search)
            }
        else {
            val http = url?.startsWith("http://") == true
            Tool(
                if (http) R.drawable.ic_triangle_alert else R.drawable.ic_shield,
                "Page protections",
                color = if (http) p.error else p.sub,
            ) {
                state.show(Card.Shield)
            }
        }
        Row(
            Modifier.weight(1f)
                .heightIn(min = 50.dp)
                .clickable(role = Role.Button, onClickLabel = "Edit address") {
                    state.show(if (entry == null) Card.New else Card.Address)
                }
                .padding(vertical = 9.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                host ?: "Search or enter an address",
                fontSize = 14.sp,
                maxLines = 1,
                overflow = if (host == null) TextOverflow.Ellipsis else TextOverflow.StartEllipsis,
                color = if (host == null) p.quiet else p.ink,
            )
        }
        if (url != null)
            Tool(R.drawable.ic_link, "Copy address", size = 18.dp) { context.copySensitive(url) }
    }
}

@Composable
private fun EngineBadge(engine: Engine, highlighted: Boolean) {
    val p = LocalShades.current
    Text(
        if (engine == Engine.Gecko) "Ge" else "Cr",
        Modifier.clearAndSetSemantics {}
            .background(p.line, RoundedCornerShape(6.dp))
            .padding(horizontal = 6.dp, vertical = 2.dp),
        color = if (highlighted) p.accent else p.sub,
        fontWeight = FontWeight.Medium,
        fontSize = 12.sp,
        lineHeight = 16.sp,
        maxLines = 1,
    )
}

@Composable
private fun Tools(state: BrowserState) {
    val tab = state.current
    Row(
        Modifier.fillMaxWidth().height(48.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Tool(R.drawable.ic_arrow_left, "Back", tab?.back == true) { tab?.travel(false) }
        Tool(R.drawable.ic_arrow_right, "Forward", tab?.forward == true) { tab?.travel(true) }
        if (tab?.loading == true) Tool(R.drawable.ic_x, "Stop loading") { tab.driver?.stop() }
        else
            Tool(R.drawable.ic_rotate_cw, "Reload", state.row != null || tab != null) {
                state.reload()
            }
        if (state.protectedSpace) {
            Tool(R.drawable.ic_lock, "Lock Space") { state.show(Card.Hide) }
        } else
            state.row?.let { row ->
                val engine = tab?.engine ?: state.localEngine(row.requested)
                IconButton(
                    onClick = { state.show(Card.TabEngine) },
                    modifier =
                        Modifier.semantics {
                            contentDescription = "Rendering engine"
                            stateDescription = engine.name
                        },
                ) {
                    EngineBadge(engine, row.tabEngine != "Inherit")
                }
            }
        Tool(R.drawable.ic_ellipsis, "Mellow Next menu") { state.show(Card.App) }
    }
}

@Composable
private fun Footer(state: BrowserState, spaces: List<SpaceChoice>, index: Int) {
    val p = LocalShades.current
    val side = state.side
    val syncIcon =
        when {
            side.connected && side.pending == 0uL -> R.drawable.ic_cloud_check
            side.connected -> R.drawable.ic_cloud_sync
            side.paired -> R.drawable.ic_cloud_off
            else -> R.drawable.ic_cloud
        }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Tool(
            if (state.docked) R.drawable.ic_panel_left_close else R.drawable.ic_panel_left,
            if (state.docked) "Hide sidebar" else "Dismiss sidebar",
            size = 18.dp,
        ) {
            if (state.docked) state.preferences { it.copy(compact = true) }
            state.revealing = false
        }
        val list = androidx.compose.foundation.lazy.rememberLazyListState()
        LaunchedEffect(index, spaces.size) {
            if (index >= 0 && list.layoutInfo.visibleItemsInfo.none { it.index == index })
                list.scrollToItem(index)
        }
        LazyRow(
            Modifier.weight(1f),
            state = list,
            horizontalArrangement = Arrangement.Center,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            itemsIndexed(spaces, key = { _, space -> space.kind.name + space.id }) { i, space ->
                val active = index == i
                Box(
                    Modifier.size(48.dp)
                        .clip(RoundedCornerShape(10.dp))
                        .semantics {
                            selected = active
                            when (space.kind) {
                                SpaceKind.ISOLATED -> stateDescription = "Isolated"
                                SpaceKind.PROTECTED ->
                                    if (!space.label.contains("Protected", ignoreCase = true))
                                        stateDescription = "Protected"
                                SpaceKind.ORDINARY -> Unit
                            }
                        }
                        .clickable(role = Role.Button) { state.chooseVisible(space) },
                    contentAlignment = Alignment.Center,
                ) {
                    Box(
                        Modifier.size(35.dp)
                            .background(
                                if (active) p.active else Color.Transparent,
                                RoundedCornerShape(12.dp),
                            ),
                        contentAlignment = Alignment.Center,
                    ) {
                        Glyph(
                            space.markerAt(i),
                            space.label,
                            19.dp,
                            if (active) spaceTint(i) else p.quiet,
                        )
                    }
                }
            }
        }
        Tool(
            syncIcon,
            "Sync, " + side.status,
            size = 20.dp,
            color = if (side.connected) p.accent else p.sub,
        ) {
            state.show(Card.Sync)
        }
    }
}

@Composable
internal fun MobileSidebar(
    state: BrowserState,
    modifier: Modifier = Modifier,
    fullyOpen: Boolean = true,
) {
    val side = state.side
    val spaces = state.visibleSpaces()
    if (spaces.isEmpty()) return
    // A previous pager can be measured until the next composition commits.
    // Replace its page count and indexed keys together on insert or removal.
    key(spaces.map { it.kind to it.id }) { SpacePager(state, side, spaces, modifier, fullyOpen) }
}

@Composable
private fun SpacePager(
    state: BrowserState,
    side: Sidebar,
    spaces: List<SpaceChoice>,
    modifier: Modifier,
    fullyOpen: Boolean,
) {
    val p = LocalShades.current
    val index = spaces.indexOfFirst { it.id == state.activeSpaceId() }.coerceAtLeast(0)
    val pager = rememberPagerState(initialPage = index) { spaces.size }
    LaunchedEffect(index, spaces.size) { if (pager.settledPage != index) pager.scrollToPage(index) }
    LaunchedEffect(pager.settledPage) {
        val target = spaces.getOrNull(pager.settledPage)
        if (pager.settledPage != index && target != null && !state.chooseVisible(target)) {
            pager.scrollToPage(index)
        }
    }
    BoxWithConstraints(modifier.background(p.wash)) {
        val short = maxHeight < 500.dp
        Column(
            Modifier.fillMaxSize().padding(horizontal = 10.dp).padding(top = 7.dp, bottom = 2.dp)
        ) {
            Row(
                Modifier.fillMaxWidth().heightIn(min = 48.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (state.selection.enabled) {
                    Tool(R.drawable.ic_x, "Clear selection") { state.selection.clear() }
                    Text(
                        "${state.selection.ids.size} selected",
                        Modifier.weight(1f)
                            .clip(RoundedCornerShape(12.dp))
                            .clickable(role = Role.Button) { state.showSelection() }
                            .padding(horizontal = 6.dp, vertical = 12.dp),
                        fontSize = 16.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = p.ink,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Tool(R.drawable.ic_ellipsis, "Selection options") { state.showSelection() }
                } else {
                    Row(
                        Modifier.weight(1f)
                            .heightIn(min = 48.dp)
                            .clip(RoundedCornerShape(12.dp))
                            .semantics {
                                when {
                                    state.protectedSpace -> stateDescription = "Protected"
                                    state.partition != null -> stateDescription = "Isolated"
                                }
                            }
                            .clickable(role = Role.Button) { state.show(Card.Space, side.spaceId) }
                            .padding(start = 12.dp),
                        horizontalArrangement = Arrangement.spacedBy(9.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Glyph(
                            when {
                                state.protectedSpace -> R.drawable.ic_lock
                                state.partition != null -> R.drawable.ic_box
                                else -> marker(index)
                            },
                            size = 19.dp,
                            color = spaceTint(index),
                        )
                        Text(
                            side.spaceName,
                            fontSize = 16.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = p.ink,
                            maxLines = 1,
                            overflow = TextOverflow.MiddleEllipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                        Glyph(R.drawable.ic_chevron_down, size = 15.dp)
                    }
                    Tool(R.drawable.ic_folder_plus, "New folder", size = 19.dp) {
                        state.show(Card.NewFolder, side.spaceId)
                    }
                    if (short) Tool(R.drawable.ic_plus, "New tab") { state.show(Card.New) }
                    else
                        Tool(R.drawable.ic_history, "History", size = 19.dp) {
                            state.show(Card.History)
                        }
                }
            }
            HorizontalPager(
                pager,
                modifier = Modifier.fillMaxWidth().weight(1f),
                key = { i -> spaces[i].kind.name + spaces[i].id },
            ) { i ->
                val space = spaces[i]
                if (i == index || !state.separate && space.kind == SpaceKind.ORDINARY) {
                    val visible =
                        if (i == index) side
                        else remember(space.id, side) { state.core.workspace(space.id) }
                    Tree(state, visible, Modifier.fillMaxSize())
                } else {
                    // Show only the directory entry until the swipe settles.
                    // Never look up another partition's rows in this Session.
                    Column(
                        Modifier.fillMaxSize(),
                        verticalArrangement = Arrangement.Center,
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        Glyph(space.markerAt(i), size = 24.dp, color = spaceTint(i))
                        Text(space.label, color = p.ink, modifier = Modifier.padding(12.dp))
                    }
                }
            }
            if (state.checkingSidebar)
                SidebarTimingMark(
                    state,
                    fullyOpen && !pager.isScrollInProgress && pager.settledPage == index,
                )
            if (!short) {
                HorizontalDivider(color = p.line)
                Row(
                    Modifier.fillMaxWidth()
                        .padding(vertical = 4.dp)
                        .heightIn(min = 48.dp)
                        .clip(RoundedCornerShape(13.dp))
                        .clickable(role = Role.Button) { state.show(Card.New) }
                        .padding(horizontal = 13.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Glyph(R.drawable.ic_plus, size = 20.dp, color = p.accent)
                    Text(
                        "New tab",
                        Modifier.weight(1f),
                        color = p.ink,
                        fontSize = 15.sp,
                        fontWeight = FontWeight.Medium,
                    )
                    if (side.rows.isNotEmpty())
                        Text(
                            side.rows.count { !it.folder }.toString(),
                            color = p.quiet,
                            fontSize = 13.sp,
                        )
                }
            }
            Address(state)
            Tools(state)
            if (!short) {
                HorizontalDivider(color = p.line)
                Footer(state, spaces, index)
            }
        }
    }
}
