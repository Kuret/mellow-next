package app.mellownext.lab

import android.os.Build
import android.view.autofill.AutofillManager
import androidx.annotation.DrawableRes
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.mellownext.core.Action
import app.mellownext.core.DropTarget
import app.mellownext.core.EditReview
import app.mellownext.core.LinkStep
import app.mellownext.core.PasswordReason
import app.mellownext.core.SpaceKind
import app.mellownext.core.buildLabel
import app.mellownext.core.searchEngines
import app.mellownext.core.webAddress
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

internal class MobileActions(
    val extension: () -> Blocker? = { null },
    val factory: (MobileTab) -> NativePage = { tab ->
        when (tab.engine) {
            Engine.Gecko -> GeckoPage(tab, requireNotNull(extension()))
            Engine.Chromium -> ChromiumPage(tab)
        }
    },
    val join: () -> Unit = {},
    val link: () -> Unit = {},
    val recoveryCode: () -> Unit = {},
    val changeServer: () -> Unit = {},
    val devices: () -> Unit = {},
    val switchProfile: () -> Unit = {},
    val profile: () -> Unit = {},
    val zen: () -> Unit = {},
    val addOpenTabs: () -> Unit = {},
    val lock: () -> Unit = {},
    val protect: (String) -> Unit = {},
    val createProtected: (String) -> Unit = {},
    val protectImport: (String?) -> Unit = {},
    val isolate: (String?, String) -> Unit = { _, _ -> },
    val leave: () -> Unit = {},
    val otherEdits: () -> Boolean = { false },
    val lab: () -> Unit = {},
    val canLinkInput: () -> Boolean = { false },
)

@Composable
internal fun Option(
    @DrawableRes glyph: Int,
    label: String,
    value: String = "",
    checked: Boolean = false,
    danger: Boolean = false,
    run: () -> Unit,
) {
    val p = LocalShades.current
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = 49.dp)
            .clip(RoundedCornerShape(11.dp))
            .semantics { if (checked) selected = true }
            .clickable(role = Role.Button, onClick = run)
            .padding(horizontal = 11.dp, vertical = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Glyph(
            glyph,
            size = 19.dp,
            color = if (danger) p.error else if (checked) p.accent else p.sub,
        )
        Text(
            label,
            Modifier.weight(1f),
            fontSize = 15.sp,
            color = if (danger) p.error else p.ink,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
        if (value.isNotEmpty())
            Text(
                value,
                fontSize = 13.sp,
                color = p.quiet,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.widthIn(max = 120.dp),
            )
        if (checked) Glyph(R.drawable.ic_check, "Selected", 18.dp, p.accent)
    }
}

@Composable
internal fun Note(value: String) {
    Text(
        value,
        Modifier.padding(horizontal = 11.dp, vertical = 9.dp),
        color = LocalShades.current.sub,
        fontSize = 14.sp,
        lineHeight = 20.sp,
    )
}

@Composable
private fun ReviewValue(label: String, value: String) {
    val p = LocalShades.current
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 11.dp, vertical = 7.dp).semantics(
            mergeDescendants = true
        ) {},
        verticalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        Text(label, color = p.sub, fontSize = 13.sp, fontWeight = FontWeight.Medium)
        Text(value, color = p.ink, fontSize = 16.sp, lineHeight = 22.sp)
    }
}

@Composable
internal fun EditReviewOptions(state: BrowserState, list: Boolean = false) {
    val side = state.side
    if (side.locked || (!list && side.conflicts == 0uL)) return
    val space = side.spaceId
    key(state, space) {
        val choices by
            produceState<List<EditReview>?>(null, side.sequence, side.conflicts) {
                value = withContext(Dispatchers.IO) { state.core.editReviews(space) }
            }
        val entries = choices
        if (entries != null && list) {
            Note(
                if (entries.isEmpty()) "No changes to review."
                else "Choose an item to compare the current version with your change."
            )
            for (choice in entries) {
                key(choice.token) {
                    Option(
                        R.drawable.ic_pencil,
                        choice.current.substringBefore('\n'),
                        choice.mine.substringBefore('\n'),
                    ) {
                        state.reviewEdit(choice)
                    }
                }
            }
        } else if (!entries.isNullOrEmpty()) {
            Option(R.drawable.ic_pencil, "Review conflicts", entries.size.toString()) {
                state.show(Card.EditReviews)
            }
        }
    }
}

@Composable
internal fun MenuDivider() = Divider()

@Composable
private fun Divider() {
    HorizontalDivider(
        Modifier.padding(horizontal = 11.dp, vertical = 6.dp),
        color = LocalShades.current.line,
    )
}

private fun engineLabel(value: String, fallback: String) =
    if (value == "Inherit") fallback else value

private val BrowserState.syncStatus
    get() = if (side.paired && core.needsUpdate()) "Update needed" else side.status

private const val NEEDS_UPDATE =
    "Another device uses a newer version. Update Mellow Next on this device to continue syncing."

private fun status(enabled: Boolean) = if (enabled) "On" else "Off"

private fun interval(days: Int) =
    when (days) {
        1 -> "1 day"
        7 -> "7 days"
        30 -> "30 days"
        else -> "Off"
    }

private fun BrowserState.title(sheet: Sheet): String =
    when (sheet.card) {
        Card.Settings -> "Settings"
        Card.Updates -> "Browser updates"
        Card.Info -> "About Mellow Next"
        Card.Appearance -> "Appearance"
        Card.SearchEngine -> "Search engine"
        Card.Space -> "Spaces"
        Card.Tab -> side.item(sheet.id)?.title ?: tabs[sheet.id]?.title ?: "Tab"
        Card.Selected -> "${sheet.batch?.tabs?.size ?: 0} selected"
        Card.ConfirmClose -> sheet.close?.title.orEmpty()
        Card.Move -> "Move to"
        Card.ConfirmMove ->
            when {
                sheet.move?.available == false -> "Move paused"
                sheet.move?.receipt != null -> "Finish this move?"
                else -> "Move only the address?"
            }
        Card.Unfinished -> "Unfinished moves"
        Card.Split -> "Split with"
        Card.Sync -> "Sync"
        Card.SidebarTiming -> "Sidebar timing"
        Card.EditReviews -> "Review conflicts"
        Card.ResolveEdit -> sheet.review?.kind.orEmpty()
        Card.SwitchProfile -> if (side.paired) "Switch to local tabs?" else "Switch to synced tabs?"
        Card.SpaceEngine -> "Engine for " + side.spaceName
        Card.TabEngine -> "Tab engine"
        Card.ConfirmEngine -> "Switch engines?"
        Card.LinkedComparison -> "Compare with linked input"
        Card.GlobalEngine -> "Default engine"
        Card.Shield -> "Page protections"
        Card.Blocked -> "${count(current?.filter?.blocking?.blocked ?: 0)} blocked on this page"
        Card.Blocking -> if (separate) "Only in this Space" else "Lists and rules"
        Card.BlockingGroup -> groupName(sheet.id) ?: "Lists"
        Card.BlockingList -> "List"
        Card.BlockingSites -> "Sites where blocking is off"
        Card.AddList -> "Add a list"
        Card.Rules -> if (separate) "My rules in this Space" else "My rules"
        Card.SpaceBlocking -> "Blocking in " + side.spaceName
        Card.CookieLists -> "Hide cookie notices?"
        Card.Hide -> if (separate) "Lock this Space?" else "Hide this session?"
        Card.Clear -> "Clear history?"
        Card.ClearSites -> "Clear site data?"
        Card.SiteInterval -> "Clear site data automatically"
        Card.KeepSites ->
            if (sites == null) "Keep Chromium site data?" else "Clear saved site data?"
        Card.RemoveSpace -> "Remove " + side.spaceName + "?"
        Card.Close -> if (side.item(sheet.id)?.folder == true) "Remove folder?" else "Close tab?"
        else -> "Mellow Next"
    }

@Composable
internal fun MobileMenu(state: BrowserState, sheet: Sheet, actions: MobileActions) {
    val p = LocalShades.current
    val id = sheet.id
    val side = state.side
    val item = side.item(id)
    val title =
        if (sheet.card == Card.SwitchProfile && (actions.otherEdits() || state.hasLocalEdits))
            "Before switching"
        else state.title(sheet)
    Column(Modifier.fillMaxWidth().padding(9.dp).semantics { paneTitle = title }) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 50.dp).padding(start = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                title,
                Modifier.weight(1f).semantics { heading() },
                fontWeight = FontWeight.SemiBold,
                fontSize = 17.sp,
                color = p.ink,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Tool(R.drawable.ic_x, "Dismiss", size = 19.dp) { state.dismiss() }
        }
        Column(Modifier.verticalScroll(rememberScrollState())) {
            when (sheet.card) {
                Card.App -> {
                    Option(R.drawable.ic_plus, "New tab") { state.show(Card.New) }
                    Option(R.drawable.ic_house, "Start page") { state.home() }
                    Option(R.drawable.ic_history, "History") { state.show(Card.History) }
                    Option(R.drawable.ic_undo_2, "Reopen closed tab") { state.restore() }
                    if (state.transfers.pending.isNotEmpty())
                        Option(R.drawable.ic_folder_input, "Unfinished moves") {
                            state.show(Card.Unfinished)
                        }
                    if (state.current != null)
                        Option(R.drawable.ic_search, "Find in page") {
                            state.revealing = false
                            state.show(Card.Find)
                        }
                    if (item != null) {
                        Divider()
                        Option(R.drawable.ic_panels_top_left, "Tab options") {
                            state.show(Card.Tab, id)
                        }
                        if (item.split || side.essentials.none { it.id == id })
                            Option(R.drawable.ic_columns_2, "Split with…") {
                                state.show(Card.Split, id)
                            }
                        Option(
                            R.drawable.ic_code_xml,
                            "Rendering engine",
                            state.current?.engine?.name ?: state.localEngine(item.requested).name,
                        ) {
                            state.show(Card.TabEngine)
                        }
                    }
                    Divider()
                    Option(R.drawable.ic_layers, "Spaces", side.spaceName) {
                        state.show(Card.Space, side.spaceId)
                    }
                    Option(R.drawable.ic_cloud, "Sync", state.syncStatus) { state.show(Card.Sync) }
                    Option(R.drawable.ic_settings, "Settings") { state.show(Card.Settings) }
                    if (state.separate) SpaceControls(state, actions)
                    else Option(R.drawable.ic_eye_off, "Hide session") { state.show(Card.Hide) }
                }
                Card.Settings -> Settings(state, actions)
                Card.Updates -> {
                    if (BuildConfig.RELEASE_UPDATES && !state.separate) {
                        val app = LocalContext.current.applicationContext
                        val scope = rememberCoroutineScope()
                        val updates = remember(state) { MobileUpdates(app, scope) }
                        UpdatePanel(updates) { state.show(Card.Settings) }
                    }
                }
                Card.Appearance -> {
                    for (name in looks) {
                        val glyph =
                            when (name) {
                                "Dusk",
                                "Graphite" -> R.drawable.ic_moon
                                "System" -> R.drawable.ic_monitor_smartphone
                                else -> R.drawable.ic_sun
                            }
                        Option(glyph, name, checked = state.prefs.appearance == name) {
                            state.preferences { it.copy(appearance = name) }
                        }
                    }
                    Divider()
                    Option(
                        R.drawable.ic_image,
                        "Start page artwork",
                        status(state.prefs.wallpaper),
                    ) {
                        state.preferences { it.copy(wallpaper = !it.wallpaper) }
                    }
                }
                Card.SearchEngine ->
                    for (name in searchEngines()) {
                        Option(R.drawable.ic_search, name, checked = state.prefs.search == name) {
                            state.preferences { it.copy(search = name) }
                            state.dismiss()
                        }
                    }
                Card.SwitchProfile -> {
                    val blocked = actions.otherEdits() || state.hasLocalEdits
                    Note(
                        if (blocked)
                            "Finish downloads, save your edits and close recovery copies in every Space first."
                        else if (side.paired)
                            "This closes open pages and pauses sync. Pending changes will sync when you switch back. Local tabs stay on this device."
                        else
                            "This closes open pages and resumes sync. Your local tabs stay in their own profile."
                    )
                    Option(R.drawable.ic_corner_left_up, "Cancel") { state.dismiss() }
                    if (!blocked && state.core.canSwitchProfile()) {
                        Option(
                            if (side.paired) R.drawable.ic_layers else R.drawable.ic_cloud,
                            if (side.paired) "Use local tabs" else "Use synced tabs",
                            run = actions.switchProfile,
                        )
                    }
                }
                Card.EditReviews -> EditReviewOptions(state, list = true)
                Card.ResolveEdit ->
                    sheet.review?.let { choice ->
                        if (choice.space == side.spaceId && !side.locked) {
                            ReviewValue("Current", choice.current)
                            ReviewValue("My change", choice.mine)
                            choice.blocked?.let { Note(it) }
                            Divider()
                            Option(R.drawable.ic_check, "Keep current") {
                                state.resolveEdit(choice, false)
                            }
                            if (choice.blocked == null)
                                Option(R.drawable.ic_undo_2, "Use my change") {
                                    state.resolveEdit(choice, true)
                                }
                            Option(R.drawable.ic_corner_left_up, "Cancel") { state.dismiss() }
                        }
                    }
                Card.SidebarTiming -> SidebarTimingMenu(state)
                Card.Sync -> {
                    val canSwitch = !state.separate && state.core.canSwitchProfile()
                    if (side.paired && state.core.needsUpdate()) Note(NEEDS_UPDATE)
                    Note(
                        if (side.paired)
                            "${state.syncStatus} · ${side.pending} pending · ${side.conflicts} past conflicts"
                        else if (canSwitch)
                            "Sync is paused. These tabs, Spaces and site data stay on this device."
                        else if (!state.separate && (actions.otherEdits() || state.hasLocalEdits))
                            "Connecting closes open pages, including local recovery copies. Save your edits first. Your local tabs stay on this device."
                        else "Only this device has these tabs."
                    )
                    if (side.paired) {
                        val core = state.core
                        val details by
                            produceState("" to false, core, side.status, side.sequence) {
                                while (true) {
                                    value = core.syncDetails() to (core.sidebarCheck() != null)
                                    kotlinx.coroutines.delay(1000)
                                }
                            }
                        if (details.first.isNotEmpty()) Note(details.first)
                        if (details.second)
                            Option(R.drawable.ic_cloud_sync, "Check sync timing") {
                                state.show(Card.SidebarTiming)
                            }
                        EditReviewOptions(state)
                    }
                    val page =
                        remember(state.core, side.paired) {
                            runCatching { state.core.deviceLink() }.getOrNull()
                        }
                    if (!state.separate && page != null && page.step != LinkStep.UNAVAILABLE) {
                        val link = page.step
                        val changing =
                            link == LinkStep.SERVER_ENTRY || link == LinkStep.SERVER_REVIEW
                        val backup = link == LinkStep.BEFORE_BACKUP || link == LinkStep.BACKUP_CODE
                        if (!backup && !changing)
                            Option(
                                R.drawable.ic_link,
                                if (side.paired) "Add a device" else "Link this device",
                            ) {
                                state.dismiss()
                                actions.link()
                            }
                        if (page.canChangeServer || changing)
                            Option(R.drawable.ic_cloud_sync, "Update server key") {
                                state.dismiss()
                                actions.changeServer()
                            }
                        if (backup || link == LinkStep.LINKED)
                            Option(R.drawable.ic_lock, "Recovery code") {
                                state.dismiss()
                                actions.recoveryCode()
                            }
                        if (side.paired)
                            Option(
                                R.drawable.ic_cloud_sync,
                                "Linked devices",
                                run = actions.devices,
                            )
                    }
                    if (state.separate) {
                        SpaceControls(state, actions)
                    } else if (side.paired) {
                        val status = side.status == "Offline"
                        Option(
                            if (status) R.drawable.ic_cloud else R.drawable.ic_cloud_off,
                            if (status) "Reconnect" else "Work offline",
                        ) {
                            state.core.setOnline(status)
                        }
                        if (side.trace.isNotEmpty())
                            Note("Last change #${side.sequence} · ${side.trace}")
                    } else if (!canSwitch) {
                        if (state.core.hasTrial())
                            Option(R.drawable.ic_cloud_sync, "Join the test") {
                                state.dismiss()
                                actions.join()
                            }
                        else
                            Option(R.drawable.ic_file_up, "Import device profile") {
                                state.dismiss()
                                actions.profile()
                            }
                    }
                    if (canSwitch && side.paired && state.core.canCopyLocalTabs())
                        Option(
                            R.drawable.ic_layers,
                            "Copy local tabs",
                            run = state.localCopy::start,
                        )
                    if (canSwitch)
                        Option(
                            if (side.paired) R.drawable.ic_layers else R.drawable.ic_cloud,
                            if (side.paired) "Switch to local tabs" else "Switch to synced tabs",
                        ) {
                            state.show(Card.SwitchProfile)
                        }
                    Note(
                        when {
                            !side.paired -> "Tabs, visits and sign-ins stay on this device."
                            state.separate ->
                                "Tab addresses, names and layout sync. Visits and sign-ins stay on this device."
                            else ->
                                "Tab addresses, names and layout sync. New visits in ordinary Spaces also sync. Earlier visits and sign-ins stay on this device."
                        }
                    )
                }
                Card.Selected -> sheet.batch?.let { SelectedActions(state, it) }
                Card.ConfirmClose ->
                    sheet.close?.let { review ->
                        Note(review.detail)
                        Option(R.drawable.ic_corner_left_up, "Cancel") { state.dismiss() }
                        Option(R.drawable.ic_x, "Close tabs", danger = true) {
                            state.closeSelection(review)
                        }
                    }
                Card.Tab ->
                    TabActions(
                        state,
                        id,
                        remember(sheet) {
                            sheet.pickup?.takeIf { it.pick.id == id } ?: state.rowPickup(id)
                        },
                    )
                Card.Space -> {
                    val visible = state.visibleSpaces()
                    visible.forEachIndexed { i, space ->
                        Option(
                            space.markerAt(i),
                            space.label,
                            checked = space.id == state.activeSpaceId(),
                        ) {
                            state.chooseVisible(space)
                        }
                    }
                    if (state.separate) {
                        SpaceControls(state, actions)
                    } else {
                        val shown = visible.map { it.id }.toSet()
                        state.core
                            .isolatedSpaces()
                            .filter { it.id !in shown }
                            .forEach { entry ->
                                Option(R.drawable.ic_box, entry.label, "Isolated") {
                                    actions.isolate(entry.id, "")
                                }
                            }
                        state.core
                            .protectedSpaces()
                            .filter { it.id !in shown }
                            .forEach { entry ->
                                Option(R.drawable.ic_lock, entry.label) {
                                    state.dismiss()
                                    actions.protect(entry.id)
                                }
                            }
                        Option(R.drawable.ic_plus, "New Space") { state.show(Card.NewSpace) }
                        Option(R.drawable.ic_box, "New isolated Space") {
                            state.show(Card.NewIsolated)
                        }
                    }
                    Divider()
                    Option(R.drawable.ic_pencil, "Rename Space") {
                        state.show(Card.RenameSpace, side.spaceId)
                    }
                    Option(
                        R.drawable.ic_code_xml,
                        "Space engine",
                        engineLabel(side.spaceEngine, "Use global default"),
                    ) {
                        state.show(Card.SpaceEngine, side.spaceId)
                    }
                    SpaceBlockingLink(state)
                    val space = side.spaces.firstOrNull { it.id == side.spaceId }
                    if (space?.empty == true && space.id != side.spaces.first().id) {
                        Option(R.drawable.ic_trash_2, "Remove Space", danger = true) {
                            state.show(Card.RemoveSpace, space.id)
                        }
                    }
                }
                Card.Move -> {
                    val pickup =
                        remember(sheet) {
                            sheet.pickup?.takeIf { it.pick.id == id } ?: state.rowPickup(id)
                        }
                    Option(R.drawable.ic_arrow_down, "Choose position…") {
                        state.show(Card.Position, id)
                    }
                    if (item != null && pickup != null) {
                        Option(R.drawable.ic_corner_left_up, "Top level of ${side.spaceName}") {
                            state.move(pickup.pick, pickup.space, DropTarget.SPACE, side.spaceId)
                        }
                        val folders =
                            remember(item, side.rows) {
                                val excluded = side.descendants(item)
                                side.rows.filter { it.folder && it.id != id && it.id !in excluded }
                            }
                        // Large trees use the searchable list in Choose position.
                        if (folders.size <= 10)
                            for (row in folders) {
                                Option(R.drawable.ic_folder, row.title) {
                                    state.place(
                                        pickup.pick,
                                        pickup.space,
                                        DropTarget.INSIDE,
                                        row.id,
                                    )
                                }
                            }
                    }
                    Divider()
                    side.spaces.forEachIndexed { index, space ->
                        if (item != null && pickup != null && space.id != side.spaceId)
                            Option(marker(index), space.name) {
                                state.move(pickup.pick, pickup.space, DropTarget.SPACE, space.id)
                            }
                    }
                    if (item?.folder == false) {
                        val targets = remember(side, sheet) { state.core.addressTargets() }
                        if (targets.isNotEmpty()) {
                            Note("Move only the address")
                            targets.forEachIndexed { index, target ->
                                val kind =
                                    when (target.kind) {
                                        SpaceKind.ORDINARY -> "Ordinary"
                                        SpaceKind.ISOLATED -> "Isolated"
                                        SpaceKind.PROTECTED -> "Protected"
                                    }
                                Option(target.markerAt(index), target.label, kind) {
                                    state.transfers.review(id, target.id)
                                }
                            }
                        }
                    }
                }
                Card.Unfinished -> {
                    for (request in state.transfers.pending) {
                        Option(
                            R.drawable.ic_folder_input,
                            request.target.label,
                            webAddress(request.url)?.host.orEmpty(),
                        ) {
                            state.transfers.review(request.tab, request.target.id)
                        }
                    }
                }
                Card.ConfirmMove ->
                    sheet.move?.let { request ->
                        val label = request.target.label
                        val destination =
                            when (request.target.kind) {
                                SpaceKind.ORDINARY -> "the ordinary Space “$label”"
                                SpaceKind.ISOLATED -> "the isolated Space “$label”"
                                SpaceKind.PROTECTED -> label
                            }
                        if (request.available) {
                            Note(
                                "A new tab in $destination will save the full address, including any query or fragment."
                            )
                            if (state.protectedSpace && request.target.kind != SpaceKind.PROTECTED)
                                Note(
                                    "Anyone with access to that Space can read the address without this Space’s password."
                                )
                            Note(
                                "Sign-ins, page history and unsaved edits stay in this Space. The original tab closes after the new tab is saved."
                            )
                        } else {
                            Note(
                                "Unlock the destination Space first. Then review the move to $destination again."
                            )
                        }
                        Note(request.url)
                        Option(R.drawable.ic_corner_left_up, "Cancel") { state.dismiss() }
                        if (request.available)
                            Option(
                                R.drawable.ic_folder_input,
                                if (request.receipt == null) "Move address" else "Finish move",
                            ) {
                                state.transfers.confirm(request)
                            }
                        if (request.receipt != null) {
                            Divider()
                            Note("Stopping keeps the original tab and any copy already saved.")
                            Option(R.drawable.ic_x, "Stop move") { state.transfers.stop(request) }
                        }
                    }
                Card.Split -> {
                    val candidates = side.rows.filter { !it.folder && !it.split && it.id != id }
                    if (candidates.isEmpty())
                        Note("Open another tab in this Space to create a split.")
                    else {
                        val origin = sheet.split
                        var stack by remember { mutableStateOf(false) }
                        Option(
                            if (stack) R.drawable.ic_rows_2 else R.drawable.ic_columns_2,
                            if (stack) "Stack vertically" else "Side by side",
                            "Switch",
                        ) {
                            stack = !stack
                        }
                        Divider()
                        for (tab in candidates) Option(R.drawable.ic_globe, tab.title) {
                            if (origin != null)
                                state.split(
                                    origin.space,
                                    origin.tab,
                                    tab.pick(),
                                    stack,
                                    origin.revision,
                                )
                        }
                    }
                }
                Card.TabEngine,
                Card.SpaceEngine,
                Card.GlobalEngine -> EngineOptions(state, sheet, actions)
                Card.LinkedComparison -> {
                    val address =
                        item?.takeIf { it.navigationId == sheet.hint && state.canLink(id) }?.url
                    if (address == null || !actions.canLinkInput())
                        Note("Reopen a loaded tab in an ordinary Space to compare engines.")
                    else {
                        Note(
                            "Open $address in Gecko and Chromium with the cookies and sign-ins of this Space. The other pane scrolls along, goes to the same address and makes the same cookie choices. Each engine uses the account you’re signed in to in that engine."
                        )
                        for (engine in listOf(Engine.Gecko, Engine.Chromium)) {
                            Option(R.drawable.ic_link_2, "Lead with $engine") {
                                state.startComparison(sheet, engine)
                            }
                        }
                    }
                    Option(R.drawable.ic_corner_left_up, "Cancel") { state.dismiss() }
                }
                Card.ConfirmEngine ->
                    sheet.switch?.let { request ->
                        Note(
                            if (request.destination != null)
                                "The new address will open in ${request.engine}. The original page will stay in Recovered on this device."
                            else
                                "Mellow Next will open the last shared address in ${request.engine} without resubmitting forms. The original page will stay in Recovered on this device."
                        )
                        Option(R.drawable.ic_corner_left_up, "Cancel") { state.dismiss() }
                        Option(R.drawable.ic_code_xml, "Switch engine") {
                            state.applyEngine(request)
                        }
                    }
                Card.Shield -> Protections(state)
                Card.Blocked -> BlockedRequests(state)
                Card.Blocking -> Blocking(state)
                Card.BlockingGroup -> BlockingGroup(state, id)
                Card.BlockingList -> BlockingList(state, id)
                Card.BlockingSites -> BlockingSites(state)
                Card.AddList -> AddList(state)
                Card.Rules -> RulesEditor(state)
                Card.SpaceBlocking -> SpaceBlocking(state)
                Card.CookieLists -> CookieLists(state)
                Card.Close -> {
                    val folder = item?.folder == true
                    Note(
                        if (folder)
                            "The tabs and folders inside will move to Recovered in this Space."
                        else if (state.tabs[sheet.id]?.addressUnsaved == true)
                            "Closing this tab will discard the unsaved address and any edits on this page."
                        else "This tab may have unsaved edits. Closing it will discard them."
                    )
                    Option(
                        R.drawable.ic_trash_2,
                        if (folder) "Remove folder" else "Close tab",
                        danger = true,
                    ) {
                        state.closeTab(id, false)
                    }
                    Option(R.drawable.ic_corner_left_up, "Cancel") { state.dismiss() }
                }
                Card.Hide -> {
                    Note(
                        if (state.protectedSpace)
                            "Locking closes all pages in this Space and discards unsaved edits. You’ll need the password to unlock it."
                        else if (state.separate)
                            "Locking closes all pages in this Space and discards unsaved edits. You can reopen it without a password."
                        else
                            "Open pages will stop and unsaved edits will be lost. Tabs stay in the sidebar. Anyone who can use this device can show the session again."
                    )
                    Option(
                        if (state.separate) R.drawable.ic_lock else R.drawable.ic_eye_off,
                        if (state.separate) "Lock Space" else "Hide session",
                    ) {
                        state.dismiss()
                        actions.lock()
                    }
                    Option(R.drawable.ic_corner_left_up, "Cancel") { state.dismiss() }
                }
                Card.KeepSites -> {
                    val enable = state.sites == null
                    Note(
                        if (enable)
                            "Chromium will keep cookies and storage in this Space after locking. Android protects these files. The Space password does not encrypt them."
                        else "This signs you out and turns off Chromium in this Space."
                    )
                    if (enable)
                        Note(
                            "This Space will use Chromium by default. Your global, Space and tab engine choices still apply."
                        )
                    Note(
                        "GeckoView data stays temporary. Open pages will close. Unsaved edits and recovery copies will be lost."
                    )
                    Option(R.drawable.ic_corner_left_up, "Cancel") { state.dismiss() }
                    Option(
                        if (enable) R.drawable.ic_check else R.drawable.ic_trash_2,
                        if (enable) "Turn on" else "Clear and turn off",
                        danger = !enable,
                    ) {
                        state.keepSitesAfterLock(enable)
                    }
                }
                Card.SiteInterval -> {
                    Note(
                        if (state.separate)
                            "The next time you open this isolated Space after the interval, Chromium signs you out of its sites. GeckoView data stays temporary."
                        else
                            "The next time you open this profile after the interval, both engines sign you out of sites in all ordinary Spaces on this device."
                    )
                    Note("Tabs and history stay. Open pages won’t be interrupted.")
                    for (days in listOf(0, 1, 7, 30)) {
                        Option(
                            R.drawable.ic_history,
                            interval(days),
                            checked = state.siteDays == days,
                        ) {
                            state.chooseSiteInterval(days)
                        }
                    }
                    Option(R.drawable.ic_corner_left_up, "Settings") { state.show(Card.Settings) }
                }
                Card.ClearSites -> {
                    Note(
                        if (state.separate)
                            "This signs you out of sites in this Space on this device."
                        else "This signs you out of sites in all ordinary Spaces on this device."
                    )
                    Note(
                        "Open pages will stop. Unsaved edits and recovery copies will be lost. Tabs, history and downloaded files will stay."
                    )
                    Option(R.drawable.ic_corner_left_up, "Cancel") { state.dismiss() }
                    Option(R.drawable.ic_trash_2, "Clear site data", danger = true) {
                        state.clearSites()
                    }
                }
                Card.Clear -> {
                    Note(
                        when {
                            state.separate ->
                                "This clears visits, closed tabs, offline addresses and saved site icons in this Space on this device. Open tabs and site data stay."
                            side.paired ->
                                "Synced visits clear on this device now and on other linked devices when they sync. Earlier visits stored only on other devices stay there. This also clears earlier visits, closed tabs, offline addresses and saved site icons on this device. Open tabs and site data stay. Encrypted copies on the sync server and in backups may remain."
                            else ->
                                "This clears visits, closed tabs, offline addresses and saved site icons on this device. Open tabs and site data stay."
                        }
                    )
                    Option(R.drawable.ic_trash_2, "Clear history", danger = true) {
                        state.clearHistory()
                    }
                    Option(R.drawable.ic_corner_left_up, "Cancel") { state.dismiss() }
                }
                Card.RemoveSpace -> {
                    Note("This empty Space will disappear on every connected device.")
                    Option(R.drawable.ic_trash_2, "Remove Space", danger = true) {
                        state.mutate { removeSpace(id) }
                    }
                    Option(R.drawable.ic_corner_left_up, "Cancel") { state.dismiss() }
                }
                Card.Info -> {
                    val context = LocalContext.current
                    val version = remember { buildLabel() }
                    Option(R.drawable.ic_info, "Version $version", "Copy") {
                        context.copySensitive("Mellow Next $version")
                        state.dismiss()
                    }
                    Note(
                        "Experimental build for test sites. Avoid signing in or entering private information."
                    )
                    Note(
                        "Android uses GeckoView and Android System WebView. The browser keeps their sign-ins separate."
                    )
                    Note(
                        "The blocker comes with the uBlock filters (GPL-3.0), EasyList and EasyPrivacy (GPL-3.0 or later, or CC BY-SA 3.0 or later), AdGuard Dutch (GPL-3.0) and uBlock Origin’s scriptlets (GPL-3.0). Other lists are downloaded when you turn them on. Icons by Lucide and Feather."
                    )
                    Option(R.drawable.ic_book_open, "Icon license") {
                        state.open("https://lucide.dev/license")
                    }
                    Option(R.drawable.ic_book_open, "EasyList and EasyPrivacy") {
                        state.open("https://easylist.to/")
                    }
                    Option(R.drawable.ic_book_open, "uBlock filters") {
                        state.open("https://github.com/uBlockOrigin/uAssets")
                    }
                    Option(R.drawable.ic_book_open, "uBlock Origin") {
                        state.open("https://github.com/gorhill/uBlock")
                    }
                    Option(R.drawable.ic_book_open, "AdGuard Dutch") {
                        state.open("https://github.com/AdguardTeam/AdguardFilters")
                    }
                    if (!state.separate)
                        Option(R.drawable.ic_flask_conical, "Open engine lab") {
                            state.dismiss()
                            actions.lab()
                        }
                }
                else -> Unit
            }
        }
    }
}

@Composable
private fun FasterGecko() {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return
    val profiles = (LocalContext.current.applicationContext as? LabApplication)?.profiles ?: return
    var faster by remember { mutableStateOf(profiles.fasterGecko) }
    Option(R.drawable.ic_monitor_smartphone, "Faster Gecko drawing", status(faster)) {
        faster = !faster
        profiles.fasterGecko = faster
    }
    Note(
        "Applies to new tabs. If a Gecko page stays blank or looks wrong, turn this off and open the page in a new tab."
    )
}

@Composable
private fun Settings(state: BrowserState, actions: MobileActions) {
    val prefs = state.prefs
    Option(R.drawable.ic_palette, "Appearance", prefs.appearance) { state.show(Card.Appearance) }
    Option(R.drawable.ic_panel_left, "Sidebar side", if (prefs.rightSide) "Right" else "Left") {
        state.preferences { it.copy(rightSide = !it.rightSide) }
    }
    Option(R.drawable.ic_monitor_smartphone, "Dock on wide screens", status(!prefs.compact)) {
        state.preferences { it.copy(compact = !it.compact) }
        state.dismiss()
    }
    Option(R.drawable.ic_search, "Search engine", prefs.search) { state.show(Card.SearchEngine) }
    Option(
        R.drawable.ic_code_xml,
        "Default engine",
        engineLabel(state.side.globalEngine, "Platform default"),
    ) {
        state.show(Card.GlobalEngine)
    }
    Option(R.drawable.ic_layers, "Spaces", state.side.spaceName) {
        state.show(Card.Space, state.side.spaceId)
    }
    FasterGecko()
    Divider()
    Option(R.drawable.ic_shield, "Page protections") { state.show(Card.Shield) }
    BlockingLink(state)
    if (!state.separate) {
        val reason = state.autofillScope?.policy?.reason
        if (
            reason != null &&
                reason != PasswordReason.UNAVAILABLE &&
                reason != PasswordReason.LOCKED
        ) {
            Option(
                R.drawable.ic_key_round,
                "Offer Android Autofill on this device",
                status(state.autofillOffers),
            ) {
                state.changeAutofillOffers(!state.autofillOffers)
            }
            Note("You still need to allow Android Autofill for each page in Page protections.")
        }
    }
    Option(R.drawable.ic_history, "Remember visits", status(prefs.rememberHistory)) {
        state.preferences { it.copy(rememberHistory = !it.rememberHistory) }
    }
    Note(
        when {
            state.separate -> "Visits in this Space stay on this device."
            state.side.paired ->
                "New visits recorded in ordinary Spaces on this device sync to your linked devices. Earlier visits stay on this device."
            else -> "Visits stay on this device."
        }
    )
    if (state.canChoosePersistence)
        Option(
            R.drawable.ic_lock,
            "Keep Chromium site data after locking",
            status(state.sites != null),
        ) {
            state.show(Card.KeepSites)
        }
    if (state.canScheduleClear) {
        Option(R.drawable.ic_history, "Clear site data automatically", interval(state.siteDays)) {
            state.show(Card.SiteInterval)
        }
    }
    Option(R.drawable.ic_trash_2, "Clear site data") { state.show(Card.ClearSites) }
    Option(R.drawable.ic_trash_2, "Clear history") { state.show(Card.Clear) }
    Option(R.drawable.ic_cloud, "Sync", state.syncStatus) { state.show(Card.Sync) }
    Divider()
    if (state.separate) {
        SpaceControls(state, actions)
    } else {
        Option(R.drawable.ic_box, "Isolated Spaces") {
            state.show(Card.Space, state.side.spaceId)
        }
    }
    if (!state.protectedSpace) {
        Option(R.drawable.ic_file_up, "Import from Zen…") {
            state.dismiss()
            actions.zen()
        }
    }
    Option(R.drawable.ic_history, "Sidebar before import") { state.imports.previous() }
    Divider()
    if (BuildConfig.RELEASE_UPDATES && !state.separate)
        Option(R.drawable.ic_download, "Browser updates") { state.show(Card.Updates) }
    Option(R.drawable.ic_info, "About Mellow Next") { state.show(Card.Info) }
}

@Composable
private fun SpaceControls(state: BrowserState, actions: MobileActions) {
    Option(R.drawable.ic_layers, "Back to Spaces", run = actions.leave)
    Option(R.drawable.ic_lock, "Lock Space") {
        state.requestManualLock(actions.lock)
    }
}

@Composable
private fun TabActions(state: BrowserState, id: String, pickup: RowPickup?) {
    val side = state.side
    val item = side.item(id)
    val context = LocalContext.current
    val tab = state.tabs[id]
    if (item != null) {
        val tile = side.essentials.any { it.id == id }
        if (!item.folder) {
            Note(tab?.url ?: item.url)
            Option(R.drawable.ic_check, "Select tabs") { state.toggleMark(id) }
            TabSound(state, id)
            Option(R.drawable.ic_link, "Copy address") {
                context.copySensitive(tab?.url ?: item.url)
                state.dismiss()
            }
            Option(
                R.drawable.ic_code_xml,
                "Rendering engine",
                tab?.engine?.name ?: state.localEngine(item.requested).name,
            ) {
                state.show(Card.TabEngine, id)
            }
            if (!tile) {
                Option(R.drawable.ic_columns_2, "Split with…") { state.show(Card.Split, id) }
                if (item.split) {
                    val split = remember(state.core, id, item.gridId) { state.core.layout(id) }
                    if (split != null) {
                        val nested = split.panes.size > 2
                        Option(
                            R.drawable.ic_arrow_left_right,
                            if (nested) "Swap with next pane" else "Swap panes",
                        ) {
                            state.swapPane(side.spaceId, id, split.gridId, split.revision)
                        }
                        if (nested) {
                            Option(R.drawable.ic_arrow_up_right, "Remove tab from split") {
                                state.detachPane(side.spaceId, id, split.gridId, split.revision)
                            }
                        }
                        Option(
                            R.drawable.ic_x,
                            if (nested) "Remove entire split" else "Remove split",
                        ) {
                            state.removeSplit(side.spaceId, split.gridId, split.revision)
                        }
                    }
                }
            }
            Divider()
            Option(
                R.drawable.ic_layout_grid,
                if (tile) "Remove from Essentials" else "Add to Essentials",
            ) {
                val pick = pickup?.pick ?: side.pick(item)
                val source = pickup?.space ?: side.spaceId
                if (tile) state.move(pick, source, DropTarget.SPACE, side.spaceId)
                else state.move(pick, source, DropTarget.ESSENTIALS)
            }
        }
        if (item.folder)
            Option(R.drawable.ic_folder_plus, "New subfolder") { state.show(Card.NewFolder, id) }
        Option(R.drawable.ic_pencil, "Rename") { state.show(Card.Rename, id) }
        Option(R.drawable.ic_folder_input, "Move to…") { state.show(Card.Move, id) }
        fun moveRelative(action: Action) {
            val pick = pickup?.pick
            state.moveRelative(
                pickup?.space ?: side.spaceId,
                action,
                pick?.id ?: item.id,
                pick?.positionId ?: item.positionId,
            )
        }
        Option(R.drawable.ic_arrow_up, "Move up") { moveRelative(Action.MOVE_UP) }
        Option(R.drawable.ic_arrow_down, "Move down") { moveRelative(Action.MOVE_DOWN) }
    } else if (tab != null && id in state.recovered) {
        Note("This local copy keeps your edits separate from the shared tab.")
        if (tab.canReplace)
            Option(R.drawable.ic_plus, "Reopen address in a new tab") { state.reopenAddress(id) }
    }
    Divider()
    Option(
        R.drawable.ic_x,
        if (item?.folder == true) "Remove folder" else "Close tab",
        danger = true,
    ) {
        state.closeTab(id)
    }
}

@Composable
private fun EngineOptions(state: BrowserState, sheet: Sheet, actions: MobileActions) {
    val action =
        when (sheet.card) {
            Card.GlobalEngine -> Action.GLOBAL_ENGINE
            Card.SpaceEngine -> Action.SPACE_ENGINE
            else -> Action.TAB_ENGINE
        }
    val row = state.side.item(sheet.id)
    val selected =
        when (action) {
            Action.GLOBAL_ENGINE -> state.side.globalEngine
            Action.SPACE_ENGINE -> state.side.spaceEngine
            else -> row?.tabEngine
        }
    val inherit =
        when (action) {
            Action.GLOBAL_ENGINE -> "Platform default"
            Action.SPACE_ENGINE -> "Use global default"
            else ->
                if (state.side.essentials.any { it.id == sheet.id }) "Use global default"
                else "Use Space default"
        }
    if (action == Action.TAB_ENGINE && row != null) {
        val active = state.tabs[sheet.id]?.engine
        val next = state.reloadEngine(row)
        val engine = active ?: next
        val version = remember(engine) { engine.runtimeVersion() }
        Note(tabEngineStatus(row.requested, next, active, version))
    }
    if (action == Action.GLOBAL_ENGINE)
        Note(
            "This sets the default for all Spaces on every device. Tab and Space overrides still take priority."
        )
    if (state.protectedSpace && !state.canUseChromium)
        Note(
            if (state.canChoosePersistence && state.sites == null)
                "This Space uses private GeckoView tabs. To use Chromium, turn on Keep Chromium site data after locking in Settings."
            else
                "WebView can’t separate site data on this device. This Space uses private GeckoView tabs."
        )
    else if (!state.canUseChromium)
        Note(
            if (state.partition != null)
                "WebView can’t separate site data on this device. This Space uses private GeckoView tabs."
            else "WebView can’t separate browser profiles on this device. Tabs open in GeckoView."
        )
    for (engine in listOf("Inherit", "Gecko", "Chromium", "WebKit")) {
        Option(
            R.drawable.ic_code_xml,
            if (engine == "Inherit") inherit else engine,
            if (engine == "WebKit" || !state.canUseChromium && engine == "Chromium") "Other devices"
            else "",
            selected == engine,
        ) {
            if (action == Action.TAB_ENGINE) state.requestEngine(sheet.id, engine)
            else state.action(action, sheet.id, engine)
        }
    }
    if (!state.canUseChromium) return
    if (action == Action.TAB_ENGINE && row != null) {
        state.comparison(sheet.id)?.let { other ->
            Divider()
            Option(R.drawable.ic_columns_2, "Compare with $other") { state.compare(sheet.id) }
            when {
                state.separate -> Note("Linked input is only available in ordinary Spaces.")
                !state.canLink(sheet.id) -> Note("Wait for the page to load before linking input.")
                !actions.canLinkInput() ->
                    Note("Linked input requires a WebView with isolated scripts.")
                else ->
                    Option(R.drawable.ic_link_2, "Compare with linked input…") {
                        state.show(Card.LinkedComparison, sheet.id, row.navigationId)
                    }
            }
        }
        Note(
            "Switching engines reopens the address. Sign-ins and page history stay with the original engine."
        )
    }
    Note(
        if (state.separate)
            "Chromium is the platform default for this Space and keeps site data after locking. GeckoView tabs use temporary storage."
        else
            "If the requested engine is unavailable here, new tabs use GeckoView and open tabs keep their current engine."
    )
}

@Composable
private fun TabSound(state: BrowserState, id: String) {
    val page = state.tabs[id] ?: return
    if (page.driver?.canMute != true) return
    Option(
        if (page.muted) R.drawable.ic_volume_2 else R.drawable.ic_volume_x,
        if (page.muted) "Unmute tab" else "Mute tab",
    ) {
        if (state.tabs[id] === page) state.toggleMute(id)
        state.dismiss()
    }
}

@Composable
private fun FormPermission(state: BrowserState, page: MobileTab) {
    if (page.access.current == null) return
    val scope = state.autofillScope ?: return
    if (!scope.eligible) {
        when (scope.policy.reason) {
            PasswordReason.DEVICE ->
                Note("Android Autofill is off on this device. You can turn it on in Settings.")
            PasswordReason.SUBSET ->
                Note(
                    "Android Autofill can’t limit suggestions to the accounts selected for this Space, so it’s off here."
                )
            PasswordReason.DISABLED -> Note("Android Autofill is off in this Space.")
            else -> Unit
        }
        return
    }
    val forms = page.forms
    val site = forms.offer ?: return
    var review by remember(site) { mutableStateOf(false) }
    if (forms.approved) {
        Option(R.drawable.ic_key_round, "Turn off Autofill", "On for this page") {
            forms.revoke()
            review = false
        }
    } else if (!review) {
        Option(R.drawable.ic_key_round, "Android Autofill…", "Off") { review = true }
    } else {
        val context = LocalContext.current
        val enabled =
            state.foreground &&
                runCatching {
                        context.getSystemService(AutofillManager::class.java)?.isEnabled == true
                    }
                    .getOrDefault(false)
        if (enabled) {
            Note(
                "Your Autofill service can read forms on this page, including forms from other sites. Check the website in each suggestion. Don’t use a suggestion for the browser itself. Use test logins only."
            )
            Note(
                "Autofill turns off when you reload, change the address, switch panes or tabs, or leave Mellow Next."
            )
            Option(R.drawable.ic_key_round, "Allow Autofill for this page") {
                if (
                    state.sheet?.card == Card.Shield &&
                        state.current === page &&
                        forms.approve(site)
                ) {
                    state.dismiss()
                    state.revealing = false
                    state.message = "Tap a form field to check for Autofill suggestions."
                }
            }
        } else {
            Note("Choose an Autofill service in Android settings, then return to this page.")
        }
        Option(R.drawable.ic_x, "Cancel") { review = false }
    }
}

@Composable
private fun Protections(state: BrowserState) {
    val tab = state.current
    val origin = tab?.activeOrigin
    if (tab != null && origin != null) {
        val shades = LocalShades.current
        val context = LocalContext.current
        val encrypted = origin.startsWith("https://")
        Column(
            Modifier.fillMaxWidth()
                .padding(horizontal = 5.dp, vertical = 4.dp)
                .background(shades.field, RoundedCornerShape(12.dp))
                .padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                if (encrypted) "HTTPS" else "Unencrypted HTTP",
                color = if (encrypted) shades.sub else shades.error,
                fontSize = 13.sp,
            )
            Text(origin, color = shades.ink, fontSize = 15.sp, fontWeight = FontWeight.Medium)
            val version = remember(tab.engine) { tab.engine.runtimeVersion() }
            Text(tab.engine.runtimeLabel(version), color = shades.sub, fontSize = 13.sp)
        }
        if (!state.separate) {
            DeviceSetup(state, tab)
            FormPermission(state, tab)
        }
        if (!state.protectedSpace)
            Option(R.drawable.ic_link, "Copy origin") {
                if (state.current === tab && tab.activeOrigin == origin)
                    context.copySensitive(origin)
                state.dismiss()
            }
        Divider()
    }
    if (tab != null && tab.hasCommit) SiteBlocking(state, tab)
    BlockingLink(state)
    Divider()
    if (state.row != null)
        Option(R.drawable.ic_code_xml, "Tab engine") { state.show(Card.TabEngine) }
    TabSound(state, state.selected)
    if (state.protectedSpace) {
        Note("Android Autofill is off in this Space. Locking closes all pages.")
        Note(
            if (tab?.engine == Engine.Chromium)
                "Chromium keeps this Space’s site data after locking. Service workers can’t access the network."
            else "GeckoView tabs share temporary site data in this Space."
        )
    } else if (state.partition != null) {
        Note(
            "GeckoView uses private storage in this Space. Android Autofill is off. Sign-ins last for this browser session."
        )
        if (state.canUseChromium)
            Note("Chromium keeps this Space’s site data in a separate WebView profile.")
    }
}
