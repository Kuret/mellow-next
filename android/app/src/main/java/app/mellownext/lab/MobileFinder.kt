package app.mellownext.lab

import androidx.annotation.DrawableRes
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.*
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.*
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.*
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.mellownext.core.Action
import app.mellownext.core.Recent
import app.mellownext.core.SavedTab
import app.mellownext.core.address
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

internal val entryCards =
    setOf(
        Card.New,
        Card.Address,
        Card.History,
        Card.Position,
        Card.Find,
        Card.Rename,
        Card.RenameSpace,
        Card.NewFolder,
        Card.NewSpace,
        Card.NewIsolated,
    )

internal data class Suggestion(
    val label: String,
    val detail: String = "",
    @DrawableRes val icon: Int = R.drawable.ic_search,
    val host: String = "",
    val key: String,
    val click: () -> Unit,
)

internal fun BrowserState.suggestions(
    sheet: Sheet,
    raw: String,
    recent: List<Recent>,
    actions: MobileActions = MobileActions(),
): List<Suggestion> = buildList {
    val query = raw.trim()
    fun visit(address: String) =
        when (sheet.card) {
            Card.New -> openNew(address, sheet)
            Card.Address -> open(address, sheet.id)
            else -> open(address)
        }
    if (sheet.card == Card.Find) return@buildList
    val current = side.item(sheet.id)
    if (sheet.card == Card.NewIsolated) {
        if (separate) return@buildList
        add(
            Suggestion(
                "Create without password",
                "Anyone with the ordinary profile can open it.",
                R.drawable.ic_box,
                key = "isolated:open",
            ) {
                if (query.isBlank()) message = "Enter a name for this Space."
                else actions.isolate(null, query)
            }
        )
        add(
            Suggestion(
                "Set password…",
                "Hides the Space name and requires a password to unlock.",
                R.drawable.ic_key_round,
                key = "isolated:protected",
            ) {
                val title = runCatching { core.protectedTitle(query) }
                title
                    .onSuccess {
                        dismiss()
                        actions.createProtected(it)
                    }
                    .onFailure { message = it.message ?: "Enter a name for this Space." }
            }
        )
        return@buildList
    }
    if (sheet.card !in listOf(Card.Address, Card.New, Card.History)) {
        if (query.isEmpty()) return@buildList
        val label = if (sheet.card in listOf(Card.NewSpace, Card.NewFolder)) "Create" else "Rename"
        add(
            Suggestion(label, query, R.drawable.ic_check, key = "action:${sheet.card.name}") {
                when (sheet.card) {
                    Card.NewSpace -> createSpace(query)
                    Card.NewFolder -> createFolder(sheet.id, query, sheet.batch?.tabs.orEmpty())
                    Card.RenameSpace -> mutate { renameSpace(sheet.id, query) }
                    Card.Rename -> action(Action.RENAME, sheet.id, query)
                    else -> Unit
                }
            }
        )
        return@buildList
    }
    if (query.startsWith('>') && sheet.card != Card.History) {
        val filter = query.drop(1).trim()
        for ((label, icon, card) in
            listOf(
                Triple("Settings", R.drawable.ic_settings, Card.Settings),
                Triple("New Space", R.drawable.ic_layers, Card.NewSpace),
                Triple("New isolated Space", R.drawable.ic_box, Card.NewIsolated),
                Triple(
                    if (protectedSpace) "Lock Space" else "Isolated Spaces",
                    R.drawable.ic_lock,
                    if (protectedSpace) Card.Hide else Card.Space,
                ),
                Triple("New folder", R.drawable.ic_folder_plus, Card.NewFolder),
                Triple("Appearance", R.drawable.ic_palette, Card.Appearance),
                Triple("History", R.drawable.ic_history, Card.History),
                Triple("Sync", R.drawable.ic_cloud, Card.Sync),
                Triple("Split with…", R.drawable.ic_columns_2, Card.Split),
                Triple("Rendering engine", R.drawable.ic_code_xml, Card.TabEngine),
            )) {
            if (card in listOf(Card.NewSpace, Card.NewIsolated) && separate) continue
            if (card == Card.Space && partition != null) continue
            if (card in listOf(Card.Split, Card.TabEngine) && current == null) continue
            if (label.contains(filter, true))
                add(
                    Suggestion(label, icon = icon, key = "command:${card.name}") {
                        show(card, if (card == Card.NewFolder) side.spaceId else sheet.id)
                    }
                )
        }
        if (!separate) {
            for (record in core.isolatedSpaces()) {
                if (record.label.contains(filter, true))
                    add(
                        Suggestion(
                            record.label,
                            "Isolated",
                            R.drawable.ic_box,
                            key = "isolated:${record.id}",
                        ) {
                            actions.isolate(record.id, "")
                        }
                    )
            }
        } else if (partition != null && "Back to Spaces".contains(filter, true))
            add(
                Suggestion(
                    "Back to Spaces",
                    icon = R.drawable.ic_layers,
                    key = "command:leave",
                    click = actions.leave,
                )
            )
        return@buildList
    }
    if (sheet.card != Card.History && query.isNotEmpty()) {
        val dest = address(query, prefs.search)
        if (dest != null) {
            add(
                Suggestion(
                    if (dest.search) query else dest.host,
                    if (dest.search) "Search with " + prefs.search else dest.url,
                    if (dest.search) R.drawable.ic_search else R.drawable.ic_arrow_up_right,
                    key = "address:${dest.search}:${dest.url}",
                ) {
                    visit(query)
                }
            )
        }
    }
    val seen = mutableSetOf<String>()
    if (sheet.card != Card.History) {
        val found = core.findTabs(sheet.space ?: side.spaceId, query, 8u)
        for (hit in found) {
            if (hit.id == sheet.id && sheet.card == Card.Address) continue
            seen += hit.url
            add(
                Suggestion(
                    hit.title,
                    "Switch to tab · " + hit.spaceName,
                    host = hit.host,
                    key = "tab:${hit.id}",
                ) {
                    switchTo(hit)
                }
            )
        }
    }
    for (entry in recent) {
        if (
            !seen.add(entry.url) ||
                (query.isNotBlank() &&
                    !entry.title.contains(query, true) &&
                    !entry.url.contains(query, true))
        )
            continue
        add(
            Suggestion(
                entry.title,
                entry.host,
                R.drawable.ic_history,
                key = "recent:${entry.url}",
            ) {
                visit(entry.url)
            }
        )
        if (sheet.card != Card.History && size >= 12) break
    }
}

@Composable
internal fun FilterChoice(label: String, active: Boolean, click: () -> Unit) {
    val p = LocalShades.current
    Box(
        Modifier.heightIn(min = 46.dp)
            .semantics { selected = active }
            .clickable(role = Role.Tab, onClick = click),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            label,
            color = if (active) p.ink else p.sub,
            fontSize = 13.sp,
            modifier =
                Modifier.clip(RoundedCornerShape(10.dp))
                    .background(
                        if (active) p.accent.copy(alpha = .14f)
                        else androidx.compose.ui.graphics.Color.Transparent
                    )
                    .padding(horizontal = 12.dp, vertical = 7.dp),
        )
    }
}

private enum class HistoryGroup(val label: String) {
    Visits("Visits"),
    Closed("Closed"),
    Offline("Offline"),
}

@Composable
private fun HistoryBar(
    state: BrowserState,
    entries: List<SavedTab>,
    group: HistoryGroup,
    select: (HistoryGroup) -> Unit,
    canClear: Boolean,
) {
    val p = LocalShades.current
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            Modifier.weight(1f).horizontalScroll(rememberScrollState()),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (entries.isEmpty())
                Text(
                    "On this device",
                    fontSize = 13.sp,
                    color = p.quiet,
                    modifier = Modifier.padding(horizontal = 6.dp),
                )
            else
                for (item in HistoryGroup.entries) {
                    if (item == HistoryGroup.Offline && entries.none { it.offline }) continue
                    if (item == HistoryGroup.Closed && entries.none { !it.offline }) continue
                    val active = item == group
                    FilterChoice(item.label, active) { select(item) }
                }
        }
        if (canClear)
            Tool(R.drawable.ic_trash_2, "Clear history", size = 18.dp) { state.show(Card.Clear) }
    }
    if (group == HistoryGroup.Offline)
        Text(
            "Another device changed the same tab. Choose an offline address to open it in a new tab.",
            fontSize = 13.sp,
            color = p.sub,
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 5.dp),
        )
}

@Composable
internal fun MobileFinder(
    state: BrowserState,
    sheet: Sheet,
    actions: MobileActions = MobileActions(),
) {
    val p = LocalShades.current
    val kind = sheet.card
    val find = kind == Card.Find
    val initial =
        when (kind) {
            Card.Address ->
                sheet.hint.ifEmpty {
                    state.tabs[sheet.id]?.url ?: state.side.item(sheet.id)?.url.orEmpty()
                }
            Card.Rename -> state.side.item(sheet.id)?.title.orEmpty()
            Card.RenameSpace -> state.side.spaceName
            else -> sheet.hint
        }
    val hint =
        when (kind) {
            Card.NewSpace -> "New Space name"
            Card.NewIsolated -> "Isolated Space name"
            Card.NewFolder -> "New folder name"
            Card.Rename,
            Card.RenameSpace -> "New name"
            Card.Find -> "Find in page"
            Card.History -> "Search history"
            Card.Position -> "Search tabs and folders"
            else -> "Search or enter an address"
        }
    val input = remember(sheet) { TextFieldState(initial, TextRange(0, initial.length)) }
    val query = input.text.toString()
    val requester = remember { FocusRequester() }
    val space = state.side.spaceId
    var group by remember(sheet, space) { mutableStateOf(HistoryGroup.Visits) }
    val arrange =
        remember(sheet, state) {
            if (kind == Card.Position)
                state.side.item(sheet.id)?.let {
                    ArrangeTab(it, space, sheet.batch, sheet.placement)
                }
            else null
        }
    if (find) LaunchedEffect(query) { state.current?.driver?.find(query, false) }
    val recent by
        produceState<List<Recent>>(emptyList(), state, kind) {
            if (kind in listOf(Card.New, Card.Address, Card.History))
                value = withContext(Dispatchers.IO) { state.core.recent() }
        }
    val saved by
        produceState<List<SavedTab>>(emptyList(), state, kind, space, state.side.sequence) {
            if (kind == Card.History)
                value = withContext(Dispatchers.IO) { state.core.savedTabs(space) }
        }
    val choices =
        remember(sheet, state.side, query, recent, actions, saved, group, arrange?.placement) {
            if (kind == Card.Position) arrange?.choices(state, state.side, query).orEmpty()
            else if (kind != Card.History || group == HistoryGroup.Visits)
                state.suggestions(sheet, query, recent, actions)
            else
                saved
                    .filter {
                        it.offline == (group == HistoryGroup.Offline) &&
                            (it.url.contains(query.trim(), true) ||
                                it.title.contains(query.trim(), true))
                    }
                    .map { tab ->
                        Suggestion(
                            tab.title,
                            tab.url,
                            R.drawable.ic_undo_2,
                            key = "saved:${tab.token}",
                        ) {
                            state.restore(tab.token)
                        }
                    }
        }
    val keys = remember(choices) { choices.map { it.key } }
    var chosenKey by
        remember(sheet, query, group, arrange?.placement) { mutableStateOf(keys.firstOrNull()) }
    SideEffect {
        if (chosenKey == null && keys.isNotEmpty()) chosenKey = keys.first()
    }
    fun activeIndex(): Int = (chosenKey ?: keys.firstOrNull())?.let(keys::indexOf) ?: -1
    val pointer = activeIndex()
    val list = androidx.compose.foundation.lazy.rememberLazyListState()
    fun submit() {
        if (find) state.current?.driver?.find(query, false)
        else choices.getOrNull(activeIndex())?.click?.invoke()
    }
    LaunchedEffect(sheet) { requester.requestFocus() }
    LaunchedEffect(pointer, choices.size) {
        if (
            pointer in choices.indices &&
                list.layoutInfo.visibleItemsInfo.none { it.index == pointer }
        )
            list.scrollToItem(pointer)
    }
    Column(Modifier.fillMaxWidth().padding(7.dp)) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 52.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Spacer(Modifier.width(10.dp))
            if (!find) {
                Glyph(
                    when (kind) {
                        Card.History -> R.drawable.ic_history
                        Card.Rename,
                        Card.RenameSpace -> R.drawable.ic_pencil
                        Card.NewSpace -> R.drawable.ic_layers
                        Card.NewIsolated -> R.drawable.ic_box
                        Card.NewFolder -> R.drawable.ic_folder_plus
                        else -> R.drawable.ic_search
                    },
                    color = p.accent,
                )
                Spacer(Modifier.width(11.dp))
            }
            BasicTextField(
                input,
                inputTransformation = InputTransformation.maxLengthReject(8192),
                modifier =
                    Modifier.weight(1f)
                        .focusRequester(requester)
                        .semantics { contentDescription = hint }
                        .onPreviewKeyEvent {
                            if (it.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
                            when (it.key) {
                                Key.DirectionDown,
                                Key.DirectionUp -> {
                                    if (choices.isEmpty()) return@onPreviewKeyEvent false
                                    val current = activeIndex()
                                    val next =
                                        when {
                                            current >= 0 ->
                                                (current +
                                                        if (it.key == Key.DirectionDown) 1 else -1)
                                                    .mod(choices.size)
                                            it.key == Key.DirectionDown -> 0
                                            else -> choices.lastIndex
                                        }
                                    chosenKey = keys[next]
                                }
                                Key.Enter,
                                Key.NumPadEnter -> submit()
                                Key.Escape -> state.dismiss()
                                else -> return@onPreviewKeyEvent false
                            }
                            true
                        },
                textStyle = TextStyle(color = p.ink, fontSize = 16.sp),
                lineLimits = TextFieldLineLimits.SingleLine,
                cursorBrush = SolidColor(p.accent),
                keyboardOptions =
                    KeyboardOptions(
                        autoCorrectEnabled = false,
                        keyboardType =
                            if (kind == Card.New || kind == Card.Address) KeyboardType.Uri
                            else KeyboardType.Text,
                        imeAction = ImeAction.Go,
                    ),
                onKeyboardAction = { submit() },
                decorator = { field ->
                    Box(
                        Modifier.fillMaxWidth().heightIn(min = 48.dp),
                        contentAlignment = Alignment.CenterStart,
                    ) {
                        if (input.text.isEmpty())
                            Text(
                                hint,
                                color = p.quiet,
                                fontSize = 16.sp,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        field()
                    }
                },
            )
            if (find) {
                Tool(R.drawable.ic_chevron_up, "Previous match") {
                    state.current?.driver?.find(query, true)
                }
                Tool(R.drawable.ic_chevron_down, "Next match") {
                    state.current?.driver?.find(query, false)
                }
            }
            Tool(R.drawable.ic_x, "Dismiss", size = 19.dp) { state.dismiss() }
        }
        if (find) return@Column
        if (kind == Card.NewIsolated)
            Text(
                "This Space has its own tabs, history, cookies and site data.",
                fontSize = 13.sp,
                color = p.sub,
                modifier = Modifier.padding(12.dp),
            )
        if (arrange != null) PlacementBar(arrange)
        if (choices.isNotEmpty() || kind == Card.History)
            HorizontalDivider(Modifier.padding(horizontal = 7.dp), color = p.line)
        if (kind == Card.History) {
            EditReviewOptions(state)
            HistoryBar(
                state,
                saved,
                group,
                { group = it },
                recent.isNotEmpty() || saved.isNotEmpty(),
            )
        }
        if (
            choices.isEmpty() &&
                (kind == Card.History || kind == Card.Position || input.text.isNotBlank())
        ) {
            Text(
                when {
                    kind == Card.Position && arrange != null ->
                        arrange.emptyMessage(state.side, query)
                    kind == Card.History && input.text.isEmpty() -> "No recent visits"
                    else -> "No matches"
                },
                Modifier.padding(14.dp),
                fontSize = 14.sp,
                color = p.sub,
            )
        }
        LazyColumn(
            Modifier.fillMaxWidth().weight(1f, fill = false).padding(top = 5.dp),
            state = list,
        ) {
            items(choices.size, key = { keys[it] }) { index ->
                val option = choices[index]
                val chosen = pointer == index && input.text.isNotEmpty()
                Row(
                    Modifier.fillMaxWidth()
                        .heightIn(min = 58.dp)
                        .clip(RoundedCornerShape(12.dp))
                        .background(
                            if (chosen) p.accent.copy(alpha = .105f)
                            else androidx.compose.ui.graphics.Color.Transparent
                        )
                        .clickable(role = Role.Button, onClick = option.click)
                        .padding(horizontal = 12.dp, vertical = 7.dp),
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (option.host.isNotBlank()) SiteSymbol(option.host)
                    else Glyph(option.icon, size = 19.dp, color = if (chosen) p.accent else p.sub)
                    Column(Modifier.weight(1f)) {
                        Text(
                            option.label,
                            color = p.ink,
                            fontSize = 15.sp,
                            fontWeight = FontWeight.Medium,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        if (option.detail.isNotBlank())
                            Text(
                                option.detail,
                                color = p.quiet,
                                fontSize = 12.sp,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                    }
                    if (chosen)
                        Glyph(R.drawable.ic_corner_down_left, size = 16.dp, color = p.accent)
                }
            }
        }
    }
}
