package app.mellownext.lab

import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.maxLengthReject
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.material3.Button
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.mellownext.core.Capabilities
import app.mellownext.core.FilterList
import app.mellownext.core.FilterPreview
import app.mellownext.core.FilterSettings
import app.mellownext.core.LabException
import app.mellownext.core.PhoneEngine
import app.mellownext.core.RuleError
import app.mellownext.core.SiteScope
import app.mellownext.core.filterCapabilities
import java.text.NumberFormat
import java.util.Locale
import kotlinx.coroutines.*

internal const val STOPPED_TITLE = "Dangerous page stopped"
internal const val STOPPED_WHY =
    "This site is on a list of sites that spread harmful software or steal passwords. Mellow Next didn’t open it."
private const val UNREADABLE =
    "Couldn’t read the blocking settings. Pages use the last rules that worked."
internal const val CUSTOM = "Custom"

internal val filterGroups =
    listOf(
        "BuiltIn" to "Built-in",
        "Ads" to "Ads",
        "Privacy" to "Privacy",
        "Malware" to "Malware",
        "Cookies" to "Cookie notices",
        "Annoyances" to "Annoyances",
        "Multipurpose" to "Multipurpose",
        "Regional" to "Regional",
        CUSTOM to "Your lists",
    )

internal fun groupName(group: String) = filterGroups.firstOrNull { it.first == group }?.second

internal fun count(n: Long): String = NumberFormat.getIntegerInstance(Locale.ENGLISH).format(n)

internal fun rules(n: Long) = "${count(n)} ${if (n == 1L) "rule" else "rules"}"

internal fun size(bytes: Long) =
    if (bytes >= 1L shl 20) String.format(Locale.ENGLISH, "%.1f MB", bytes / 1048576.0)
    else "${count(maxOf(1L, bytes / 1024))} KB"

internal fun age(at: Long, now: Long): String {
    val minutes = (now - at) / 60
    return when {
        minutes <= 1 -> "just now"
        minutes < 60 -> "$minutes minutes ago"
        minutes < 120 -> "1 hour ago"
        minutes < 1440 -> "${minutes / 60} hours ago"
        minutes < 2880 -> "yesterday"
        else -> "${minutes / 1440} days ago"
    }
}

internal fun kindName(kind: String) =
    when (kind.lowercase(Locale.ROOT)) {
        "document" -> "Page"
        "frame" -> "Frame"
        "script" -> "Script"
        "style" -> "Style sheet"
        "image" -> "Image"
        "font" -> "Font"
        "media" -> "Media"
        "fetch" -> "Background request"
        "object" -> "Plug-in content"
        "ping" -> "Ping"
        "popup" -> "Pop-up"
        "websocket" -> "WebSocket"
        else -> "Other"
    }

internal fun Engine.capabilities() =
    filterCapabilities(
        if (this == Engine.Gecko) PhoneEngine.GECKO_VIEW else PhoneEngine.ANDROID_WEB_VIEW
    )

/** Names only what this engine leaves out. */
internal fun Engine.limits(found: Capabilities = capabilities()): String {
    val missing =
        listOf(
                found.websockets to "block WebSocket connections",
                found.redirects to "replace blocked files",
                found.removeparam to "remove tracking from addresses",
                (found.procedural && found.scriptlets) to "run a list’s advanced page rules",
                found.csp to "apply a list’s security policies",
                found.counts to "count what it blocks",
            )
            .filterNot { it.first }
            .map { it.second }
    val line =
        when (missing.size) {
            0 -> "$name supports every rule type that Mellow Next uses."
            1 -> "$name can’t ${missing[0]}."
            else -> "$name can’t ${missing.dropLast(1).joinToString(", ")} or ${missing.last()}."
        }
    val scope =
        if (found.siteScope == SiteScope.EXACT_HOST)
            " After you turn blocking off, another part of the site may need a reload."
        else ""
    // No capability says this, and it lets a real part of the ads through.
    val chain =
        if (this == Engine.Chromium)
            " On a redirect it checks only the first address, and it misses some service worker requests. Gecko supports all of these."
        else ""
    return line + scope + chain
}

/** One step of a change for a site, in the form that the session takes. */
internal data class SiteEdit(val exact: Boolean, val on: Boolean?)

/**
 * An entry for one host wins over the one for its site. So a choice for the whole site also takes
 * that one away. An entry that only repeats the setting above it goes too, except in a Space that
 * inherits another entry for the same site.
 */
internal fun siteEdits(
    page: SiteChoice,
    usual: Boolean,
    exact: Boolean,
    on: Boolean,
    separate: Boolean,
): List<SiteEdit> {
    val above = if (exact) page.siteOn ?: usual else usual
    val value = on.takeIf { separate || on != above }
    return buildList {
        if ((if (exact) page.hostOn else page.siteOn) != value) add(SiteEdit(exact, value))
        if (!exact && page.hostOn != null) add(SiteEdit(true, on.takeIf { separate }))
    }
}

internal val FilterSettings.usual
    get() = spaceEnabled ?: enabled

internal class FilterView(val filters: SpaceFilters, val settings: FilterSettings?)

/** Null while the blocker is still opening. */
@Composable
private fun filterView(state: BrowserState): FilterView? {
    val opened by state.filters.collectAsState()
    val filters = (opened as? FilterState.Open)?.filters
    val space = state.side.spaceId
    val view by
        produceState<FilterView?>(null, filters, space, state.filterChanges) {
            if (filters == null) {
                value = null
                return@produceState
            }
            // Downloads report their progress only in the settings.
            while (true) {
                value =
                    withContext(Dispatchers.IO) {
                        FilterView(filters, runCatching { filters.settings(space) }.getOrNull())
                    }
                delay(1000)
            }
        }
    return view
}

@Composable
internal fun Toggle(
    @DrawableRes glyph: Int,
    label: String,
    on: Boolean,
    note: String = "",
    change: (Boolean) -> Unit,
) {
    val p = LocalShades.current
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = 53.dp)
            .clip(RoundedCornerShape(11.dp))
            .toggleable(on, role = Role.Switch, onValueChange = change)
            .padding(horizontal = 11.dp, vertical = 7.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Glyph(glyph, size = 19.dp, color = if (on) p.accent else p.sub)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(label, fontSize = 15.sp, color = p.ink, overflow = TextOverflow.Ellipsis, maxLines = 3)
            if (note.isNotEmpty()) Text(note, fontSize = 13.sp, color = p.sub, lineHeight = 18.sp)
        }
        Switch(checked = on, onCheckedChange = null)
    }
}

@Composable
private fun Entry(label: String, note: String, value: String, run: (() -> Unit)? = null) {
    val p = LocalShades.current
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = 49.dp)
            .semantics(mergeDescendants = true) {}
            .padding(horizontal = 11.dp, vertical = 7.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                label,
                fontSize = 15.sp,
                color = p.ink,
                maxLines = 2,
                overflow = TextOverflow.StartEllipsis,
            )
            if (note.isNotEmpty()) Text(note, fontSize = 13.sp, color = p.sub)
        }
        if (run == null) Text(value, fontSize = 13.sp, color = p.quiet)
        else TextButton(onClick = run) { Text(value) }
    }
}

private fun BrowserState.switchSite(
    page: MobileTab,
    url: String,
    choice: SiteChoice,
    settings: FilterSettings,
    exact: Boolean,
    on: Boolean,
) {
    val space = side.spaceId
    val edits = siteEdits(choice, settings.usual, exact, on, separate)
    changeFilters(page) { for (edit in edits) setSite(space, url, edit.exact, edit.on) }
}

/** The switch for the site on screen, what was blocked there, and what this engine leaves out. */
@Composable
internal fun SiteBlocking(state: BrowserState, tab: MobileTab) {
    val url = tab.url
    val view = filterView(state)
    val settings = view?.settings
    val space = state.side.spaceId
    val choice by
        produceState<SiteChoice?>(null, view, url, space) {
            value =
                view?.let { withContext(Dispatchers.IO) { runCatching { it.filters.site(space, url) } } }
                    ?.getOrNull()
        }
    val page = choice
    if (view != null && settings == null) Note(UNREADABLE)
    if (page != null && settings != null) {
        val siteOn = page.siteOn ?: settings.usual
        fun change(exact: Boolean, on: Boolean) =
            state.switchSite(tab, url, page, settings, exact, on)
        Toggle(
            R.drawable.ic_shield,
            "Blocking ${if (siteOn) "on" else "off"} for ${page.site}",
            siteOn,
            if (!settings.usual && !siteOn) "Blocking is off in this Space." else "",
        ) {
            change(false, it)
        }
        if (page.host != null)
            Toggle(R.drawable.ic_globe, "Only for ${page.host}", page.on) { change(true, it) }
        val seen = tab.filter.blocking
        if (seen != null && tab.engine.capabilities().counts) {
            if (seen.enabled != page.on) Note("Reload the page to apply this.")
            else if (seen.rows.isEmpty()) Note("${count(seen.blocked)} blocked on this page")
            else
                Option(
                    R.drawable.ic_list_filter,
                    "${count(seen.blocked)} blocked on this page",
                    "Show",
                ) {
                    state.show(Card.Blocked)
                }
        }
        if (page.on)
            Option(R.drawable.ic_circle_alert, "Site not working?", "Turn off, reload") {
                change(false, false)
            }
        else
            Option(R.drawable.ic_undo_2, "Turn back on", "Reload") { change(false, true) }
    }
    Note(tab.engine.limits())
}

@Composable
internal fun BlockingLink(state: BrowserState) {
    Option(
        R.drawable.ic_list_filter,
        if (state.separate) "Only in this Space" else "Lists and rules",
    ) {
        state.show(Card.Blocking)
    }
}

@Composable
internal fun BlockedRequests(state: BrowserState) {
    val seen = state.current?.filter?.blocking
    Note(
        (if ((seen?.rows?.size ?: 0) >= PageBlocking.MAX_ROWS) "Showing 100 entries. " else "") +
            "These blocked requests stay in memory until you leave the page."
    )
    for (row in seen?.rows.orEmpty()) Entry(row.host, kindName(row.kind), count(row.count))
    Back(state, "Page protections", Card.Shield)
}

@Composable
private fun Back(state: BrowserState, label: String, card: Card) =
    Option(R.drawable.ic_arrow_left, label) { state.show(card) }

@Composable
private fun Opening(view: FilterView?) = Note(if (view == null) "Opening the lists…" else UNREADABLE)

private fun now() = System.currentTimeMillis() / 1000

internal fun FilterList.detail(now: Long): String {
    val parts = mutableListOf<String>()
    if (rules > 0u) parts += rules(rules.toLong())
    val at = updated
    val problem = error
    when {
        updating -> parts += "Updating…"
        at != null -> parts += "Updated ${age(at, now)}"
        rules > 0u -> parts += "Came with Mellow Next"
        on -> parts += "Not downloaded yet"
    }
    return parts.joinToString(" · ") + if (problem != null) "\n$problem" else ""
}

internal fun listProblems(lists: List<FilterList>): String {
    val (kept, missing) = lists.filter { it.on && it.error != null }.partition { it.rules > 0u }
    fun lists(n: Int) = if (n == 1) "1 list" else "$n lists"
    val parts = mutableListOf<String>()
    if (kept.size == 1) parts += "1 list couldn’t be updated. Its last copy stays in use."
    else if (kept.isNotEmpty())
        parts += "${kept.size} lists couldn’t be updated. Their last copies stay in use."
    if (missing.isNotEmpty()) parts += "${lists(missing.size)} couldn’t be downloaded yet."
    return parts.joinToString(" ").ifEmpty { "Changes apply to pages you open from now on." }
}

/** Settings, Lists and rules. A separate Space only adds to what it inherits. */
@Composable
internal fun Blocking(state: BrowserState) {
    val view = filterView(state)
    val settings = view?.settings
    if (settings == null) {
        Opening(view)
        return
    }
    if (state.separate) {
        Note(
            "This Space uses the lists and rules of your ordinary Spaces. What you add here stays in this Space."
        )
        SpaceBlockingLink(state, settings)
    } else {
        Toggle(R.drawable.ic_shield, "Block ads and trackers", settings.enabled) { on ->
            state.changeFilters { setEnabled(on) }
        }
        Note(listProblems(settings.lists))
        if (settings.offerCookieLists)
            Option(R.drawable.ic_eye_off, "Hide cookie notices?") { state.show(Card.CookieLists) }
        MenuDivider()
        for ((group, name) in filterGroups) {
            val lists = settings.lists.filter { it.group == group }
            if (lists.isNotEmpty())
                Option(
                    R.drawable.ic_library,
                    name,
                    "${lists.count { it.on }} of ${lists.size}",
                ) {
                    state.show(Card.BlockingGroup, group)
                }
        }
        Option(R.drawable.ic_plus, "Add a list…") { state.show(Card.AddList) }
        val last = settings.lists.filter { it.on }.mapNotNull { it.updated }.maxOrNull()
        Option(
            R.drawable.ic_refresh_cw,
            "Update now",
            if (settings.lists.any { it.updating }) "Updating…" else last?.let { age(it, now()) }.orEmpty(),
        ) {
            state.updateLists()
        }
        MenuDivider()
    }
    val own = settings.rules.lines().count { it.isNotBlank() }
    Option(R.drawable.ic_pencil, "My rules", if (own == 0) "" else rules(own.toLong())) {
        state.show(Card.Rules)
    }
    Option(
        R.drawable.ic_globe,
        "Sites where blocking is off",
        settings.sites.count { !it.on }.toString(),
    ) {
        state.show(Card.BlockingSites)
    }
    Back(state, "Settings", Card.Settings)
}

@Composable
internal fun BlockingGroup(state: BrowserState, group: String) {
    val settings = filterView(state)?.settings
    when (group) {
        "Cookies" ->
            Note(
                "These lists hide the question. They don’t answer it, and a few sites stop working without an answer."
            )
        "Malware" -> Note("These lists can also stop a dangerous page before it opens.")
    }
    for (list in settings?.lists.orEmpty().filter { it.group == group }) {
        key(list.id) {
            if (group == CUSTOM)
                Entry(list.name, (if (list.on) "On · " else "Off · ") + list.detail(now()), "Open") {
                    state.show(Card.BlockingList, list.id)
                }
            else
                Toggle(R.drawable.ic_library, list.name, list.on, list.detail(now())) { on ->
                    state.changeFilters { setList(list.id, on) }
                }
        }
    }
    if (group == CUSTOM) Option(R.drawable.ic_plus, "Add a list…") { state.show(Card.AddList) }
    Back(state, "Lists and rules", Card.Blocking)
}

@Composable
internal fun BlockingList(state: BrowserState, id: String) {
    val context = LocalContext.current
    val settings = filterView(state)?.settings
    val list = settings?.lists?.firstOrNull { it.id == id }
    if (list != null) {
        Note("${if (list.trusted) "Trusted" else "Standard"} · ${list.detail(now())}\n${list.url}")
        Toggle(R.drawable.ic_library, "Use this list", list.on) { on ->
            state.changeFilters { setList(id, on) }
        }
        Option(R.drawable.ic_link, "Copy address") { context.copySensitive(list.url) }
        Option(R.drawable.ic_trash_2, "Remove list", danger = true) {
            state.changeFilters { removeList(id) }
            state.show(Card.Blocking)
        }
    } else if (settings != null) Note("This list is no longer available.")
    Back(state, "Lists and rules", Card.Blocking)
}

@Composable
internal fun BlockingSites(state: BrowserState) {
    val settings = filterView(state)?.settings
    val space = state.side.spaceId
    val off = settings?.sites.orEmpty().filter { !it.on }.sortedBy { it.host }
    if (settings != null && off.isEmpty())
        Note(
            "No site has blocking turned off. If a site doesn’t work, open Page protections on its page."
        )
    for (site in off) {
        key(site.host, site.exact) {
            val scope = if (site.exact) "Only this host" else "And its subdomains"
            val url = "https://${site.host}/"
            // In an ordinary Space every entry is its own.
            if (site.own || !state.separate)
                Entry(site.host, scope, "Remove") {
                    state.changeFilters { setSite(space, url, site.exact, null) }
                }
            else
                Entry(site.host, "$scope · Off in ordinary Spaces", "Turn on here") {
                    state.changeFilters { setSite(space, url, site.exact, true) }
                }
        }
    }
    Back(state, if (state.separate) "Only in this Space" else "Lists and rules", Card.Blocking)
}

@Composable
internal fun SpaceBlockingLink(state: BrowserState, known: FilterSettings? = null) {
    val settings = known ?: filterView(state)?.settings
    val value =
        when (settings?.spaceEnabled) {
            true -> "On"
            false -> "Off"
            null -> if (settings == null) "" else if (settings.enabled) "Follow (on)" else "Follow (off)"
        }
    Option(R.drawable.ic_shield, "Blocking in this Space", value) { state.show(Card.SpaceBlocking) }
}

@Composable
internal fun SpaceBlocking(state: BrowserState) {
    val view = filterView(state)
    val settings = view?.settings
    if (settings == null) {
        Opening(view)
        return
    }
    val space = state.side.spaceId
    Note("Follow uses the switch in Lists and rules. A choice for one site still takes priority.")
    for ((value, label) in listOf(null to "Follow", true to "On", false to "Off")) {
        Option(
            R.drawable.ic_shield,
            label,
            if (value != null) "" else if (settings.enabled) "Now on" else "Now off",
            checked = settings.spaceEnabled == value,
        ) {
            state.changeFilters { setSpace(space, value) }
        }
    }
    Back(state, "Spaces", Card.Space)
}

@Composable
internal fun CookieLists(state: BrowserState) {
    Note(
        "Mellow Next can hide the cookie notices that sites show. It doesn’t answer them, and a few sites stop working without an answer. You can change this in Lists and rules."
    )
    var answer by remember { mutableStateOf(false) }
    // Leaving without a choice means "Not now". The question comes only once.
    DisposableEffect(Unit) {
        onDispose { state.changeFilters { answerCookieLists(answer) } }
    }
    Option(R.drawable.ic_x, "Not now") { state.dismiss() }
    Option(R.drawable.ic_eye_off, "Hide cookie notices") {
        answer = true
        state.dismiss()
    }
}

@Composable
private fun Field(
    input: androidx.compose.foundation.text.input.TextFieldState,
    label: String,
    hint: String,
    modifier: Modifier = Modifier,
    lines: TextFieldLineLimits = TextFieldLineLimits.SingleLine,
    limit: Int,
    style: TextStyle = TextStyle(fontSize = 15.sp),
) {
    val p = LocalShades.current
    val shape = RoundedCornerShape(12.dp)
    BasicTextField(
        input,
        modifier
            .fillMaxWidth()
            .background(p.field, shape)
            .border(1.dp, p.edge, shape)
            .semantics { contentDescription = label },
        inputTransformation = InputTransformation.maxLengthReject(limit),
        textStyle = style.copy(color = p.ink),
        lineLimits = lines,
        cursorBrush = SolidColor(p.accent),
        keyboardOptions =
            KeyboardOptions(
                capitalization = KeyboardCapitalization.None,
                autoCorrectEnabled = false,
                keyboardType = KeyboardType.Uri,
            ),
        decorator = { field ->
            Box(Modifier.padding(horizontal = 13.dp, vertical = 12.dp)) {
                if (input.text.isEmpty()) Text(hint, color = p.quiet, style = style)
                field()
            }
        },
    )
}

@Composable
private fun ColumnScope.Buttons(content: @Composable RowScope.() -> Unit) =
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 11.dp, vertical = 7.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
        content = content,
    )

/** Shows what a list contains before it is added. Nothing is saved until the last button. */
@Composable
internal fun AddList(state: BrowserState) {
    val p = LocalShades.current
    val filters = filterView(state)?.filters
    val input = rememberTextFieldState()
    val scope = rememberCoroutineScope()
    var found by remember { mutableStateOf<FilterPreview?>(null) }
    var failure by remember { mutableStateOf<String?>(null) }
    var checking by remember { mutableStateOf<Job?>(null) }
    var trusted by remember { mutableStateOf(false) }
    var saving by remember { mutableStateOf(false) }
    val offer = found
    if (offer == null) {
        Column(Modifier.padding(horizontal = 11.dp, vertical = 5.dp)) {
            Field(input, "Address of the list", "https://", limit = 4096)
        }
        failure?.let { Text(it, Modifier.padding(horizontal = 11.dp), color = p.error, fontSize = 14.sp) }
        Note(
            if (checking != null) "Checking the list…"
            else "Mellow Next downloads the list and shows what is in it before you add it."
        )
        Column {
            Buttons {
                TextButton(
                    onClick = {
                        checking?.cancel()
                        state.show(Card.Blocking)
                    }
                ) {
                    Text("Cancel")
                }
                Button(
                    enabled = filters != null && checking == null && input.text.isNotBlank(),
                    onClick = {
                        failure = null
                        val address = input.text.toString().trim()
                        checking = scope.launch {
                            val result =
                                withContext(Dispatchers.IO) {
                                    runCatching { requireNotNull(filters).preview(address, false) }
                                }
                            checking = null
                            found = result.getOrNull()
                            failure =
                                result.exceptionOrNull()?.let {
                                    (it as? LabException)?.message ?: "Couldn’t check this list."
                                }
                        }
                    },
                ) {
                    Text("Check list")
                }
            }
        }
        return
    }
    val total = offer.network.toLong() + offer.cosmetic.toLong() + offer.scriptlets.toLong()
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 11.dp, vertical = 6.dp),
        verticalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        Text(
            offer.title.ifBlank { offer.url },
            fontSize = 17.sp,
            fontWeight = FontWeight.SemiBold,
            color = p.ink,
        )
        Text(offer.url, fontSize = 13.sp, color = p.sub)
        Text("${rules(total)} · ${size(offer.bytes.toLong())}", fontSize = 14.sp, color = p.ink)
        Text(
            "${count(offer.network.toLong())} network · ${count(offer.cosmetic.toLong())} cosmetic · ${count(offer.scriptlets.toLong())} scriptlet",
            fontSize = 14.sp,
            color = p.sub,
        )
        if (offer.needsTrust > 0u)
            Text(
                "${rules(offer.needsTrust.toLong())} ${if (offer.needsTrust == 1u) "works" else "work"} only if you trust this list",
                fontSize = 14.sp,
                color = p.sub,
            )
        if (offer.unsupported > 0u)
            Text(
                "${rules(offer.unsupported.toLong())} not supported",
                fontSize = 14.sp,
                color = p.sub,
            )
        if (offer.sample.isNotEmpty())
            Text(
                offer.sample.take(6).joinToString("\n"),
                Modifier.fillMaxWidth()
                    .background(p.field, RoundedCornerShape(10.dp))
                    .horizontalScroll(rememberScrollState())
                    .padding(10.dp),
                fontFamily = FontFamily.Monospace,
                fontSize = 12.sp,
                softWrap = false,
                color = p.sub,
            )
    }
    Option(R.drawable.ic_shield, "Standard", checked = !trusted) { trusted = false }
    Option(R.drawable.ic_key_round, "Trusted", checked = trusted) { trusted = true }
    if (trusted)
        Note(
            "A trusted list can change cookies and stored data on the sites you visit. Choose Trusted only if you know who makes this list."
        )
    Column {
        Buttons {
            TextButton(onClick = { found = null }) { Text("Back") }
            Button(
                enabled = !saving,
                onClick = {
                    saving = true
                    state.changeFilters { addList(offer.url, offer.title, trusted) }
                    state.show(Card.BlockingGroup, CUSTOM)
                },
            ) {
                Text(if (trusted) "Add as trusted list" else "Add list")
            }
        }
    }
}

/** The editor keeps what the owner typed. Lines with a mistake stay here and are not saved. */
@Composable
internal fun RulesEditor(state: BrowserState) {
    val p = LocalShades.current
    val view = filterView(state)
    val settings = view?.settings
    if (settings == null) {
        Opening(view)
        return
    }
    val space = state.side.spaceId
    val scope = rememberCoroutineScope()
    var opened by remember(space) { mutableStateOf(settings.rules) }
    val input = rememberTextFieldState(settings.rules)
    var errors by remember { mutableStateOf<List<Pair<String, RuleError>>>(emptyList()) }
    var failure by remember { mutableStateOf<String?>(null) }
    var saving by remember { mutableStateOf(false) }
    Note("One rule per line, in the same form as in uBlock Origin.")
    Column(Modifier.padding(horizontal = 11.dp)) {
        Field(
            input,
            "My rules, one per line",
            "||example.com^",
            lines = TextFieldLineLimits.MultiLine(minHeightInLines = 7, maxHeightInLines = 14),
            limit = 64 * 1024,
            style = TextStyle(fontSize = 14.sp, fontFamily = FontFamily.Monospace, lineHeight = 20.sp),
        )
    }
    val text = input.text.toString()
    val lines = remember(text) { text.lines() }
    // A mistake stays in view until its line changes.
    val open = errors.filter { (line, error) -> lines.getOrNull(error.line.toInt() - 1) == line }
    for ((_, error) in open.take(20))
        Text(
            "Line ${error.line}: ${error.reason}",
            Modifier.padding(horizontal = 11.dp, vertical = 3.dp),
            color = p.error,
            fontSize = 14.sp,
        )
    if (open.isNotEmpty())
        Note(
            if (open.size == 1) "The other lines are saved. Correct this one and save again."
            else "The other lines are saved. Correct these ${open.size} lines and save again."
        )
    failure?.let { Text(it, Modifier.padding(horizontal = 11.dp, vertical = 3.dp), color = p.error, fontSize = 14.sp) }
    Column {
        Buttons {
            TextButton(
                enabled = text != opened,
                onClick = {
                    errors = emptyList()
                    input.setTextAndPlaceCursorAtEnd(opened)
                },
            ) {
                Text("Discard changes")
            }
            Button(
                enabled = !saving && text != opened,
                onClick = {
                    saving = true
                    failure = null
                    scope.launch {
                        val result =
                            withContext(Dispatchers.IO) {
                                runCatching { view.filters.saveRules(space, opened, text) }
                            }
                        saving = false
                        failure =
                            result.exceptionOrNull()?.let {
                                (it as? LabException)?.message ?: "Couldn’t save your rules."
                            }
                        val found = result.getOrNull() ?: return@launch
                        val typed = text.lines()
                        errors = found.map { typed.getOrElse(it.line.toInt() - 1) { "" } to it }
                        val wrong = found.map { it.line.toInt() - 1 }.toSet()
                        opened = typed.filterIndexed { i, _ -> i !in wrong }.joinToString("\n")
                        state.changeFilters {}
                        if (found.isEmpty())
                            state.message = "Rules saved. They apply to pages you open from now on."
                    }
                },
            ) {
                Text("Save")
            }
        }
    }
    Toggle(
        R.drawable.ic_key_round,
        "Allow trusted rules",
        settings.rulesTrusted,
        "Trusted rules can change cookies and stored data on the sites you visit.",
    ) { on ->
        state.changeFilters { setRulesTrusted(space, on) }
    }
    Back(state, if (state.separate) "Only in this Space" else "Lists and rules", Card.Blocking)
}
