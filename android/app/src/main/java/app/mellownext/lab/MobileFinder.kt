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
import app.mellownext.core.HistoryVisit
import app.mellownext.core.Recent
import app.mellownext.core.SavedTab
import app.mellownext.core.address
import java.time.Instant
import java.time.ZonedDateTime
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private const val FINDER_SUGGESTION_LIMIT = 12
private const val FINDER_TAB_LIMIT = 8u
private const val HISTORY_SUGGESTION_LIMIT = 20u
private const val HISTORY_PAGE_SIZE = 50u
private const val HISTORY_MORE_KEY = "history:more"
private const val MAX_VISIT_MS = 253402300799999L

private val visitTimeFormat = DateTimeFormatter.ofPattern("HH:mm")
private val visitDayFormat = DateTimeFormatter.ofPattern("d MMM, HH:mm")
private val visitFullFormat = DateTimeFormatter.ofPattern("d MMM yyyy, HH:mm")
private val whitespace = Regex("\\s+")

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
    val meta: String = "",
    val click: () -> Unit,
)

internal fun formatVisitTime(visitedMs: Long, now: ZonedDateTime = ZonedDateTime.now()): String {
    if (visitedMs !in 1L..MAX_VISIT_MS) return ""
    val stamp = Instant.ofEpochMilli(visitedMs).atZone(now.zone)
    val date = stamp.toLocalDate()
    val today = now.toLocalDate()
    return when {
        date == today -> "Today, " + stamp.format(visitTimeFormat)
        date == today.minusDays(1) -> "Yesterday, " + stamp.format(visitTimeFormat)
        date.year == today.year -> stamp.format(visitDayFormat)
        else -> stamp.format(visitFullFormat)
    }
}

private fun matchesTokens(query: String, title: String, url: String, host: String): Boolean {
    if (query.isEmpty()) return true
    val tokens = query.split(whitespace)
    return tokens.all { token ->
        token.isEmpty() ||
            title.contains(token, true) ||
            url.contains(token, true) ||
            host.contains(token, true)
    }
}

internal fun BrowserState.historyChoices(
    visits: List<HistoryVisit>,
    hasMore: Boolean,
    loadingMore: Boolean,
    now: ZonedDateTime = ZonedDateTime.now(),
    loadMore: () -> Unit,
): List<Suggestion> = buildList {
    if (side.locked) return@buildList
    for (entry in visits) {
        add(
            Suggestion(
                label = entry.title.ifBlank { entry.host.ifBlank { entry.url } },
                detail = entry.host,
                icon = R.drawable.ic_history,
                key = "visit:${entry.id}",
                meta = formatVisitTime(entry.visitedMs, now),
            ) {
                open(entry.url)
            }
        )
    }
    if (hasMore) {
        add(
            Suggestion(
                label = if (loadingMore) "Loading older visits…" else "Older visits",
                detail = if (loadingMore) "" else "Load more from history",
                icon = R.drawable.ic_chevron_down,
                key = HISTORY_MORE_KEY,
            ) {
                if (!loadingMore) loadMore()
            }
        )
    }
}

internal fun BrowserState.suggestions(
    sheet: Sheet,
    raw: String,
    recent: List<Recent>,
    actions: MobileActions = MobileActions(),
): List<Suggestion> = buildList {
    if (side.locked) return@buildList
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
                    Card.RenameSpace,
                    Card.Rename -> submitRename(sheet, query)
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
        val found = core.findTabs(sheet.space ?: side.spaceId, query, FINDER_TAB_LIMIT)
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
        if (sheet.card != Card.History && size >= FINDER_SUGGESTION_LIMIT) break
        if (!seen.add(entry.url)) continue
        add(
            Suggestion(
                entry.title.ifBlank { entry.host.ifBlank { entry.url } },
                entry.host,
                R.drawable.ic_history,
                key = "recent:${entry.url}",
            ) {
                visit(entry.url)
            }
        )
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

private data class LoadedSuggestions(
    val state: BrowserState? = null,
    val space: String = "",
    val query: String = "",
    val entries: List<Recent> = emptyList(),
)

private data class LoadedHistory(
    val state: BrowserState? = null,
    val space: String = "",
    val query: String = "",
    val entries: List<HistoryVisit> = emptyList(),
    val next: String = "",
    val loaded: Boolean = false,
    val loadingMore: Boolean = false,
)

private data class LoadedSaved(
    val state: BrowserState? = null,
    val space: String = "",
    val entries: List<SavedTab> = emptyList(),
)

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
                    if (!state.separate && state.side.paired) "Synced across devices"
                    else "On this device",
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
    val trimmed = query.trim()
    val requester = remember { FocusRequester() }
    val space = state.side.spaceId
    val locked = state.side.locked
    val historyRev = state.historyRevision
    val suggestionKind = kind == Card.New || kind == Card.Address
    val suggestionSpace = sheet.space ?: space
    var group by remember(sheet, space) { mutableStateOf(HistoryGroup.Visits) }
    val arrange =
        remember(sheet, state) {
            if (kind == Card.Position)
                (sheet.pickup?.takeIf { it.pick.id == sheet.id } ?: state.rowPickup(sheet.id))
                    ?.let { ArrangeTab(it.row, it.pick, it.space, sheet.batch, sheet.placement) }
            else null
        }
    if (find) LaunchedEffect(query) { state.current?.driver?.find(query, false) }
    val scope = rememberCoroutineScope()
    val historyIo = remember(state) { Dispatchers.IO.limitedParallelism(1) }
    val currentHistoryRev by rememberUpdatedState(historyRev)
    var loadedSuggestions by remember(state, sheet) { mutableStateOf(LoadedSuggestions()) }
    LaunchedEffect(state, sheet, suggestionSpace, locked, trimmed, historyRev) {
        if (!suggestionKind || locked || trimmed.startsWith('>')) {
            loadedSuggestions = LoadedSuggestions()
            return@LaunchedEffect
        }
        val entries =
            withContext(historyIo) {
                state.core.historySuggestions(trimmed, HISTORY_SUGGESTION_LIMIT)
            }
        if (!state.side.locked) {
            loadedSuggestions = LoadedSuggestions(state, suggestionSpace, trimmed, entries)
        }
    }
    val recent =
        if (
            suggestionKind &&
                !locked &&
                !trimmed.startsWith('>') &&
                loadedSuggestions.state === state &&
                loadedSuggestions.space == suggestionSpace &&
                loadedSuggestions.query == trimmed
        )
            loadedSuggestions.entries
        else emptyList()
    var loadedHistory by remember(state, sheet) { mutableStateOf(LoadedHistory()) }
    var hasVisits by remember(state, sheet, space, locked, historyRev) { mutableStateOf(false) }
    var moreJob by remember(state, sheet) { mutableStateOf<Job?>(null) }
    DisposableEffect(state, sheet, space, locked, trimmed, historyRev, group) {
        onDispose {
            moreJob?.cancel()
            moreJob = null
        }
    }
    LaunchedEffect(state, sheet, space, locked, trimmed, historyRev) {
        moreJob?.cancel()
        moreJob = null
        if (kind != Card.History || locked) {
            loadedHistory = LoadedHistory()
            return@LaunchedEffect
        }
        val sameContext =
            loadedHistory.state === state &&
                loadedHistory.space == space &&
                loadedHistory.query == trimmed
        if (!sameContext) {
            loadedHistory = LoadedHistory(state = state, space = space, query = trimmed)
        }
        val knownVisits = hasVisits
        val (page, anyVisits) =
            withContext(historyIo) {
                val found = state.core.historyPage(trimmed, "", HISTORY_PAGE_SIZE)
                val any =
                    when {
                        found.entries.isNotEmpty() -> true
                        trimmed.isEmpty() -> false
                        knownVisits -> true
                        else -> state.core.historyPage("", "", 1u).entries.isNotEmpty()
                    }
                found to any
            }
        if (!state.side.locked) {
            loadedHistory =
                LoadedHistory(
                    state = state,
                    space = space,
                    query = trimmed,
                    entries = page.entries,
                    next = page.next,
                    loaded = true,
                    loadingMore = false,
                )
            hasVisits = anyVisits
        }
    }
    val activeHistory =
        if (
            kind == Card.History &&
                !locked &&
                loadedHistory.state === state &&
                loadedHistory.space == space &&
                loadedHistory.query == trimmed
        )
            loadedHistory
        else LoadedHistory(state = state, space = space, query = trimmed, loaded = locked)
    var loadedSaved by remember(state, sheet) { mutableStateOf(LoadedSaved()) }
    LaunchedEffect(state, sheet, space, locked, state.side.sequence, historyRev) {
        if (kind != Card.History || locked) {
            loadedSaved = LoadedSaved()
            return@LaunchedEffect
        }
        val entries = withContext(Dispatchers.IO) { state.core.savedTabs(space) }
        if (!state.side.locked) {
            loadedSaved = LoadedSaved(state, space, entries)
        }
    }
    val saved =
        if (
            kind == Card.History &&
                !locked &&
                loadedSaved.state === state &&
                loadedSaved.space == space
        )
            loadedSaved.entries
        else emptyList()
    LaunchedEffect(saved, group) {
        if (
            (group == HistoryGroup.Closed && saved.none { !it.offline }) ||
                (group == HistoryGroup.Offline && saved.none { it.offline })
        ) {
            group = HistoryGroup.Visits
        }
    }
    var chosenKey by
        remember(sheet, suggestionSpace, query, group, arrange?.placement) {
            mutableStateOf<String?>(null)
        }
    var keyboardNav by
        remember(sheet, suggestionSpace, query, group, arrange?.placement) {
            mutableStateOf(false)
        }
    fun loadMore() {
        if (kind != Card.History || state.side.locked) return
        val current = loadedHistory
        if (
            current.state !== state ||
                current.space != space ||
                current.query != trimmed ||
                !current.loaded ||
                current.loadingMore ||
                current.next.isEmpty()
        )
            return
        val expectedRev = currentHistoryRev
        loadedHistory = current.copy(loadingMore = true)
        moreJob?.cancel()
        moreJob = scope.launch {
            val page =
                withContext(historyIo) {
                    state.core.historyPage(current.query, current.next, HISTORY_PAGE_SIZE)
                }
            if (
                !state.side.locked &&
                    currentHistoryRev == expectedRev &&
                    loadedHistory.state === current.state &&
                    loadedHistory.space == current.space &&
                    loadedHistory.query == current.query
            ) {
                val seenIds = loadedHistory.entries.mapTo(mutableSetOf()) { it.id }
                val added = page.entries.filter { seenIds.add(it.id) }
                loadedHistory =
                    loadedHistory.copy(
                        entries = loadedHistory.entries + added,
                        next = if (added.isEmpty()) "" else page.next,
                        loadingMore = false,
                    )
                if (chosenKey == HISTORY_MORE_KEY && added.isNotEmpty()) {
                    chosenKey = "visit:${added.first().id}"
                }
            }
        }
    }
    val choices =
        remember(
            sheet,
            state.side,
            query,
            recent,
            activeHistory,
            actions,
            saved,
            group,
            arrange?.placement,
        ) {
            if (locked) emptyList()
            else if (kind == Card.Position) arrange?.choices(state, state.side, query).orEmpty()
            else if (kind == Card.History && group == HistoryGroup.Visits)
                state.historyChoices(
                    activeHistory.entries,
                    activeHistory.next.isNotEmpty(),
                    activeHistory.loadingMore,
                    loadMore = ::loadMore,
                )
            else if (kind != Card.History) state.suggestions(sheet, query, recent, actions)
            else
                saved
                    .filter {
                        it.offline == (group == HistoryGroup.Offline) &&
                            matchesTokens(trimmed, it.title, it.url, it.host)
                    }
                    .map { tab ->
                        Suggestion(
                            tab.title.ifBlank { tab.host.ifBlank { tab.url } },
                            tab.url,
                            R.drawable.ic_undo_2,
                            key = "saved:${tab.token}",
                        ) {
                            state.restore(tab.token)
                        }
                    }
        }
    val keys = remember(choices) { choices.map { it.key } }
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
                                    keyboardNav = true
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
        if (choices.isNotEmpty() || (kind == Card.History && !locked))
            HorizontalDivider(Modifier.padding(horizontal = 7.dp), color = p.line)
        if (kind == Card.History && !locked) {
            EditReviewOptions(state)
            HistoryBar(
                state,
                saved,
                group,
                { group = it },
                hasVisits || activeHistory.entries.isNotEmpty() || saved.isNotEmpty(),
            )
        }
        if (
            !locked &&
                choices.isEmpty() &&
                (kind == Card.History || kind == Card.Position || input.text.isNotBlank())
        ) {
            Text(
                when {
                    kind == Card.Position && arrange != null ->
                        arrange.emptyMessage(state.side, query)
                    kind == Card.History && group == HistoryGroup.Visits && !activeHistory.loaded ->
                        if (trimmed.isEmpty()) "Loading history…" else "Searching…"
                    kind == Card.History && trimmed.isEmpty() -> "No visits"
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
                val chosen = pointer == index && (input.text.isNotEmpty() || keyboardNav)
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
                        if (option.detail.isNotBlank() || option.meta.isNotBlank()) {
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                if (option.detail.isNotBlank())
                                    Text(
                                        option.detail,
                                        Modifier.weight(1f, fill = false),
                                        color = p.quiet,
                                        fontSize = 12.sp,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                if (option.detail.isNotBlank() && option.meta.isNotBlank())
                                    Text(
                                        "·",
                                        Modifier.clearAndSetSemantics {},
                                        color = p.quiet,
                                        fontSize = 12.sp,
                                    )
                                if (option.meta.isNotBlank())
                                    Text(
                                        option.meta,
                                        color = p.quiet,
                                        fontSize = 12.sp,
                                        maxLines = 1,
                                    )
                            }
                        }
                    }
                    if (chosen)
                        Glyph(R.drawable.ic_corner_down_left, size = 16.dp, color = p.accent)
                }
            }
        }
    }
}
