package app.mellownext.lab

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.mellownext.core.Sidebar
import app.mellownext.core.ZenPin
import app.mellownext.core.ZenReport
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

@Composable
internal fun MobileImport(state: BrowserState, actions: MobileActions) {
    val flow = state.imports
    val p = LocalShades.current
    val report = flow.report
    val backup = flow.copy
    var chooseDestination by remember(report?.ticket) { mutableStateOf(false) }
    val title =
        when {
            state.sheet?.card == Card.BeforeImport -> "Sidebar before import"
            chooseDestination -> "Choose a protected Space"
            !report?.sources.isNullOrEmpty() -> "Choose what to import"
            report?.canImport == false && report.protectedNote == null -> "Nothing new to import"
            else -> "Import from Zen"
        }
    Column(Modifier.fillMaxWidth().padding(11.dp).semantics { paneTitle = title }) {
        Row(
            Modifier.fillMaxWidth().padding(start = 9.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Glyph(
                if (backup == null) R.drawable.ic_file_up else R.drawable.ic_history,
                color = p.accent,
            )
            Text(
                title,
                Modifier.weight(1f).padding(horizontal = 11.dp).semantics { heading() },
                fontWeight = FontWeight.SemiBold,
                fontSize = 17.sp,
                color = p.ink,
            )
            Tool(R.drawable.ic_x, "Dismiss", enabled = !flow.saving, size = 19.dp) {
                state.dismiss()
            }
        }
        when {
            backup != null -> PreviousSidebar(state, backup)
            chooseDestination && flow.canProtect -> {
                val destinations = remember(report?.ticket) { state.core.protectedSpaces() }
                InfoLine(R.drawable.ic_lock, "Only the selected Space can receive this import.")
                LazyColumn(Modifier.weight(1f, fill = false)) {
                    itemsIndexed(destinations) { _, entry ->
                        ImportChoice(
                            R.drawable.ic_lock,
                            entry.label,
                            "Unlock to review the selected files",
                        ) {
                            actions.protectImport(entry.id)
                        }
                    }
                    item {
                        ImportChoice(
                            R.drawable.ic_plus,
                            "New protected Space",
                            "Create a password before you review the selected files",
                        ) {
                            actions.protectImport(null)
                        }
                    }
                }
            }
            report != null && !flow.selecting && report.sources.isNotEmpty() -> {
                InfoLine(R.drawable.ic_layers, "Destination · ${report.destination}")
                LazyColumn(Modifier.weight(1f, fill = false)) {
                    itemsIndexed(report.sources) { index, source ->
                        ImportChoice(
                            R.drawable.ic_layers,
                            source.label,
                            source.detail,
                            enabled = !flow.adding,
                        ) {
                            flow.select(index)
                        }
                    }
                }
                if (flow.canAddOpenTabs || flow.adding) {
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = 5.dp, vertical = 2.dp),
                        horizontalArrangement = Arrangement.Start,
                    ) {
                        AddOpenTabsButton(flow.adding, actions.addOpenTabs)
                    }
                }
            }
            report != null && !flow.selecting && !flow.saving ->
                Review(state, report, actions) { chooseDestination = true }
            else ->
                Box(Modifier.fillMaxWidth().padding(22.dp), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator(Modifier.size(27.dp), color = p.accent)
                }
        }
    }
}

@Composable
internal fun ImportChoice(
    icon: Int,
    label: String,
    detail: String,
    enabled: Boolean = true,
    choose: () -> Unit,
) {
    val p = LocalShades.current
    Row(
        Modifier.fillMaxWidth()
            .padding(4.dp)
            .clip(RoundedCornerShape(13.dp))
            .background(p.field)
            .clickable(enabled = enabled, role = Role.Button, onClick = choose)
            .padding(horizontal = 13.dp, vertical = 11.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Glyph(icon, color = p.sub)
        Column(Modifier.weight(1f)) {
            Text(label, color = p.ink, fontWeight = FontWeight.Medium, fontSize = 15.sp)
            Text(detail, color = p.sub, fontSize = 13.sp, lineHeight = 18.sp)
        }
        Glyph(R.drawable.ic_arrow_right, size = 17.dp, color = p.quiet)
    }
}

@Composable
internal fun InfoLine(icon: Int, label: String) {
    val p = LocalShades.current
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 7.dp, vertical = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(11.dp),
    ) {
        Glyph(icon, size = 18.dp, color = p.quiet)
        Text(label, Modifier.weight(1f), fontSize = 13.sp, lineHeight = 18.sp, color = p.sub)
    }
}

@Composable
private fun Stat(value: UInt, label: String, modifier: Modifier) {
    val p = LocalShades.current
    Column(modifier.padding(8.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Text(value.toString(), fontSize = 20.sp, fontWeight = FontWeight.Medium, color = p.ink)
        Text(label, fontSize = 12.sp, color = p.sub)
    }
}

@Composable
private fun AddressChoice(label: String, url: String, chosen: Boolean, choose: () -> Unit) {
    val p = LocalShades.current
    val shape = RoundedCornerShape(11.dp)
    Row(
        Modifier.fillMaxWidth()
            .padding(vertical = 3.dp)
            .clip(shape)
            .border(1.dp, if (chosen) p.accent else p.line, shape)
            .selectable(selected = chosen, role = Role.RadioButton, onClick = choose)
            .padding(11.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Glyph(
            if (chosen) R.drawable.ic_circle_dot else R.drawable.ic_circle,
            size = 19.dp,
            color = if (chosen) p.accent else p.sub,
        )
        Column(Modifier.weight(1f)) {
            Text(label, color = p.quiet, fontSize = 12.sp)
            Text(
                url,
                color = p.ink,
                fontSize = 14.sp,
                maxLines = 1,
                modifier = Modifier.horizontalScroll(rememberScrollState()),
            )
        }
    }
}

private fun formatSnapshotDate(millis: ULong?): String? =
    millis
        ?.takeIf { it <= 253402300799999uL }
        ?.let {
            Instant.ofEpochMilli(it.toLong())
                .atZone(ZoneId.systemDefault())
                .format(DateTimeFormatter.ofPattern("d MMMM yyyy · HH:mm"))
        }

@Composable
private fun AddOpenTabsButton(adding: Boolean, onClick: () -> Unit) {
    val p = LocalShades.current
    TextButton(onClick = onClick, enabled = !adding) {
        if (adding) {
            CircularProgressIndicator(
                Modifier.size(15.dp).clearAndSetSemantics {},
                strokeWidth = 2.dp,
                color = p.accent,
            )
            Spacer(Modifier.width(8.dp))
        }
        Text("Add open tabs…")
    }
}

@Composable
private fun ColumnScope.Review(
    state: BrowserState,
    r: ZenReport,
    actions: MobileActions,
    protect: () -> Unit,
) {
    val p = LocalShades.current
    var which by remember(r.ticket) { mutableIntStateOf(0) }
    // The session picker rereads the snapshot. Match the complete pair of
    // addresses, since a tab can have navigated under the same ID.
    var current by remember { mutableStateOf(emptySet<ZenPin>()) }
    val ordinaryPins = remember(r.ticket) { r.pins.filterNot { it.essential }.toSet() }
    Column(
        Modifier.weight(1f, fill = false)
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 6.dp)
    ) {
        val date = remember(r.collectedMs) { formatSnapshotDate(r.collectedMs) }
        val openDate = remember(r.openCollectedMs) { formatSnapshotDate(r.openCollectedMs) }
        if (date != null)
            Text(
                date,
                Modifier.padding(start = 7.dp, bottom = 11.dp),
                color = p.quiet,
                fontSize = 13.sp,
            )
        r.destination?.let { target ->
            InfoLine(
                R.drawable.ic_layers,
                r.source?.let { "$it → $target" }
                    ?: "This snapshot has no containers or locked Spaces you can import into $target.",
            )
        }
        Column(
            Modifier.fillMaxWidth()
                .clip(RoundedCornerShape(15.dp))
                .background(p.field)
                .padding(vertical = 5.dp)
        ) {
            Row {
                if (r.destination == null) Stat(r.spaces, "Spaces", Modifier.weight(1f))
                Stat(r.tabs, "Tabs", Modifier.weight(1f))
                Stat(r.essentials, "Essentials", Modifier.weight(1f))
            }
            Text(
                "Folders  ${r.folders}     ·     Splits  ${r.splits}",
                Modifier.align(Alignment.CenterHorizontally).padding(bottom = 6.dp),
                fontSize = 13.sp,
                color = p.sub,
            )
        }
        Spacer(Modifier.height(6.dp))
        r.openTabs?.let { count ->
            val detail =
                openDate?.let { "Session file · $count new · $it" } ?: "Session file · $count new"
            InfoLine(R.drawable.ic_file_up, detail)
        }
        if (r.existing > 0u)
            InfoLine(R.drawable.ic_check, "Already imported or closed here · ${r.existing}")
        r.protectedNote?.let {
            InfoLine(R.drawable.ic_lock, it)
            if (r.destination == null) {
                InfoLine(
                    R.drawable.ic_layers,
                    "For containers, open an isolated Space and choose Import from Zen there.",
                )
                if (state.imports.canProtect)
                    TextButton(onClick = protect) { Text("Review in a protected Space…") }
            }
        }
        r.skippedNote?.let { InfoLine(R.drawable.ic_circle_alert, it) }
        if (r.onlyPins && r.openTabs == null)
            InfoLine(
                R.drawable.ic_bookmark,
                "The only new tabs were pinned in Zen. Zen may have saved ordinary tabs in a separate session file.",
            )
        if (state.imports.canAddOpenTabs || state.imports.adding) {
            AddOpenTabsButton(state.imports.adding, actions.addOpenTabs)
        }
        r.pins.getOrNull(which)?.let { pin ->
            key(pin.tab) {
                Row(
                    Modifier.padding(start = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        if (pin.essential) "Address for this Essential" else "Address for this pin",
                        Modifier.weight(1f),
                        color = p.ink,
                        fontSize = 14.sp,
                        fontWeight = FontWeight.Medium,
                    )
                    if (r.pins.size > 1) {
                        Tool(R.drawable.ic_arrow_left, "Previous pin", enabled = which > 0) {
                            which--
                        }
                        Text("${which+1} / ${r.pins.size}", fontSize = 12.sp, color = p.quiet)
                        Tool(
                            R.drawable.ic_arrow_right,
                            "Next pin",
                            enabled = which < r.pins.lastIndex,
                        ) {
                            which++
                        }
                    }
                }
                Column(Modifier.selectableGroup().padding(bottom = 6.dp)) {
                    AddressChoice("Pinned", pin.pinnedUrl, pin !in current) {
                        current -= pin
                    }
                    AddressChoice("Current", pin.currentUrl, pin in current) {
                        current += pin
                    }
                }
            }
        }
        if (ordinaryPins.size > 1) {
            val reset = current.containsAll(ordinaryPins)
            TextButton(
                enabled = !state.imports.adding,
                onClick = {
                    current = if (reset) current - ordinaryPins else current + ordinaryPins
                },
            ) {
                Text(
                    if (reset) "Use Pinned for ${ordinaryPins.size} pins"
                    else "Use Current for ${ordinaryPins.size} pins"
                )
            }
        }
        if (r.canImport) {
            if (r.paired)
                InfoLine(
                    R.drawable.ic_cloud,
                    "Imported tabs sync to paired devices. Pages load when you select them.",
                )
            else
                InfoLine(
                    R.drawable.ic_hard_drive,
                    "Imported tabs stay on this device. Pages load when you select them.",
                )
            InfoLine(
                R.drawable.ic_history,
                "Importing saves your current sidebar as the recovery copy and replaces any earlier copy. Use synthetic data only.",
            )
        }
    }
    Row(
        Modifier.fillMaxWidth().padding(5.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.End),
    ) {
        TextButton(onClick = { state.dismiss() }) { Text(if (r.canImport) "Cancel" else "Done") }
        if (r.canImport)
            Button(
                onClick = {
                    state.imports.confirm(r.pins.filter { it in current }.map { it.tab }.toSet())
                },
                enabled = !state.imports.adding,
                shape = RoundedCornerShape(13.dp),
            ) {
                Text("Import")
            }
    }
}

@Composable
private fun ColumnScope.PreviousSidebar(state: BrowserState, copy: Sidebar) {
    val p = LocalShades.current
    var deleting by remember { mutableStateOf(false) }
    if (deleting) {
        InfoLine(
            R.drawable.ic_triangle_alert,
            "Delete the recovery copy from this device? Your current tabs and Spaces will stay as they are.",
        )
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
            TextButton(onClick = { deleting = false }) { Text("Cancel") }
            TextButton(onClick = { state.imports.delete() }) {
                Text("Delete permanently", color = p.error)
            }
        }
        return
    }
    val spaces = copy.spaces
    val i = spaces.indexOfFirst { it.id == copy.spaceId }.coerceAtLeast(0)
    Row(verticalAlignment = Alignment.CenterVertically) {
        Tool(R.drawable.ic_arrow_left, "Previous Space", enabled = spaces.size > 1) {
            state.imports.previous(spaces[(i + spaces.size - 1) % spaces.size].id)
        }
        Text(
            copy.spaceName,
            Modifier.weight(1f),
            color = p.ink,
            fontSize = 16.sp,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Tool(R.drawable.ic_arrow_right, "Next Space", enabled = spaces.size > 1) {
            state.imports.previous(spaces[(i + 1) % spaces.size].id)
        }
    }
    val items = remember(copy) { copy.essentials + copy.rows }
    if (items.isEmpty()) InfoLine(R.drawable.ic_folder_open, "This Space was empty.")
    else {
        InfoLine(R.drawable.ic_history, "Select an address to open a new tab in the current Space.")
        LazyColumn(Modifier.weight(1f, fill = false)) {
            itemsIndexed(items, key = { _, row -> row.id }) { index, row ->
                Row(
                    Modifier.fillMaxWidth()
                        .heightIn(min = 51.dp)
                        .clip(RoundedCornerShape(11.dp))
                        .then(
                            if (!row.folder) Modifier.clickable { state.imports.openCopy(row.id) }
                            else Modifier
                        )
                        .padding(
                            start = (10 + 12 * row.depth.toInt().coerceIn(0, 8)).dp,
                            end = 10.dp,
                            top = 6.dp,
                            bottom = 6.dp,
                        ),
                    horizontalArrangement = Arrangement.spacedBy(11.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Glyph(
                        when {
                            row.folder -> R.drawable.ic_folder
                            index < copy.essentials.size -> R.drawable.ic_star
                            else -> R.drawable.ic_globe
                        },
                        size = 17.dp,
                    )
                    Column(Modifier.weight(1f)) {
                        Text(
                            row.title,
                            color = p.ink,
                            fontSize = 14.sp,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        if (!row.folder)
                            Text(
                                row.url,
                                color = p.sub,
                                fontSize = 12.sp,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                    }
                    if (!row.folder) Glyph(R.drawable.ic_arrow_up_right, size = 15.dp)
                }
            }
        }
    }
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
        TextButton(onClick = { deleting = true }) { Text("Delete copy…", color = p.error) }
        TextButton(onClick = { state.dismiss() }) { Text("Done") }
    }
}
