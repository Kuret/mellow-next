package app.mellownext.lab

import androidx.compose.runtime.*
import app.mellownext.core.*
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.selects.onTimeout
import kotlinx.coroutines.selects.select

private const val ADDRESS_WARNING =
    "Couldn’t save the new address. Copy it before closing this page."

internal enum class Card {
    New,
    Address,
    History,
    EditReviews,
    ResolveEdit,
    Find,
    NewFolder,
    NewSpace,
    NewIsolated,
    Rename,
    RenameSpace,
    App,
    Tab,
    Selected,
    ConfirmClose,
    Space,
    Settings,
    Updates,
    ImportZen,
    BeforeImport,
    CopyLocal,
    Appearance,
    SearchEngine,
    GlobalEngine,
    SpaceEngine,
    TabEngine,
    ConfirmEngine,
    LinkedComparison,
    Sync,
    SidebarTiming,
    SwitchProfile,
    Split,
    Move,
    Position,
    ConfirmMove,
    Unfinished,
    Shield,
    Blocked,
    Blocking,
    BlockingGroup,
    BlockingList,
    BlockingSites,
    AddList,
    Rules,
    SpaceBlocking,
    CookieLists,
    Info,
    Close,
    RemoveSpace,
    Hide,
    Clear,
    ClearSites,
    SiteInterval,
    KeepSites,
}

// A fresh identity for each opening, even if the target and title are unchanged.
internal class RenameDraft(private var ticket: RenameTicket?) {
    fun take() = ticket.also { ticket = null }
}

internal data class SplitSource(val space: String, val tab: TabPick, val revision: String?)

internal data class RowPickup(val space: String, val row: Row, val pick: TabPick)

internal data class Sheet(
    val card: Card,
    val id: String = "",
    val hint: String = "",
    val switch: EngineRequest? = null,
    val move: AddressMove? = null,
    val batch: TabBatch? = null,
    val placement: DropTarget? = null,
    val close: CloseReview? = null,
    val review: EditReview? = null,
    // The ordinary Space where New tab was opened. The page behind the sheet
    // can take the sidebar to another Space before the address is submitted.
    val space: String? = null,
    val rename: RenameDraft? = null,
    val split: SplitSource? = null,
    val pickup: RowPickup? = null,
)

internal data class EngineRequest(
    val id: String,
    val revision: String,
    val engine: Engine,
    val choice: String? = null,
    val destination: String? = null,
)

internal fun Sidebar.item(id: String): Row? =
    essentials.firstOrNull { it.id == id } ?: rows.firstOrNull { it.id == id }

internal fun Sidebar.visibleRows(folded: Set<String>): List<Row> {
    if (folded.isEmpty()) return rows
    var skip: Int? = null
    return rows.filter { row ->
        val depth = row.depth.toInt()
        if (depth > (skip ?: Int.MAX_VALUE)) false
        else {
            skip = if (row.folder && row.id in folded) depth else null
            true
        }
    }
}

/**
 * An unfolded or large screen shows every pane, like the desktop. A narrow one shows the focused
 * pane and a phone on its side the focused pair. The shared tree is never rewritten to fit the
 * screen.
 */
internal fun Layout.project(focused: String, wide: Boolean, short: Boolean): List<String> {
    val shown = if (short) pair.tabs else panes.map { it.tab }
    return if (wide && focused in shown) shown else listOf(focused)
}

internal class BrowserState(
    val core: Session,
    initial: Preferences = core.preferences(),
    private val io: CoroutineDispatcher = Dispatchers.IO,
    private val profiles: Boolean = !core.isIsolated(),
) {
    var window: BrowserPartitions? = null

    /** Set before the first page opens. Without it an engine keeps every page closed. */
    var filters: StateFlow<FilterState> = MutableStateFlow(FilterState.Failed)
    val protectedSpace = core.isProtected()
    private val openedSites =
        try {
            core.prepareMobileSites(profiles)
        } catch (_: LabException.Save) {
            // Keep the sidebar available for cleanup. Never hand a renderer
            // an expired store or silently switch to a shared default.
            null
        }
    var sites by mutableStateOf(openedSites?.key?.let { MobileSites(it) })
        private set

    var siteDays by mutableIntStateOf(openedSites?.clearAfterDays?.toInt() ?: 0)
        private set

    private var siteError by mutableStateOf(openedSites == null)
    val canScheduleClear
        get() = sites != null && (!separate || canUseChromium)

    var sitePartition = core.partitionId()?.let { MobilePartition(it, sites, protectedSpace) }
        private set

    val partition
        get() = sitePartition.takeUnless { protectedSpace }

    val separate = sitePartition != null
    val canUseChromium
        get() = profiles && sites != null

    val canChoosePersistence
        get() = !siteError && protectedSpace && (profiles || sites != null)

    // WebView always writes a named profile. It is unavailable to a
    // protected Space until this device opts in to persistent storage.
    // Every Space starts with Chromium, like the desktop. GeckoView takes over
    // where WebView can't keep this Space's site data apart. Isolated
    // GeckoView sessions must stay private to exclude ordinary extensions.
    // This local fallback must never turn into a synced override.
    val platformEngine
        get() = if (canUseChromium) Engine.Chromium else Engine.Gecko

    fun localEngine(requested: String, current: Engine? = null) =
        if (canUseChromium) engineFor(requested, platformEngine, current) else Engine.Gecko

    var prefs by mutableStateOf(initial)
        private set

    private var revision = core.revision()
    var historyRevision by mutableStateOf(core.historyRevision())
        private set

    var side by mutableStateOf(core.readSidebar(initial.spaceId))
        private set

    private val passwords = MobilePasswords(core)
    var autofillScope by mutableStateOf(passwords.autofillScope(side.spaceId))
        private set

    var autofillOffers by mutableStateOf(passwords.offersEnabled())
        private set

    private var changingOffers by mutableStateOf(false)

    private fun refreshAutofill() {
        autofillOffers = passwords.offersEnabled()
        val next = passwords.autofillScope(side.spaceId)
        if (autofillScope != next) {
            autofillScope = next
            // An Essential can stay loaded across a Space change, even in a hidden pane.
            tabs.values.forEach { it.forms.revoke() }
        }
    }

    fun changeAutofillOffers(enabled: Boolean) {
        if (!active || !foreground || separate || side.locked || changingOffers || detached()) return
        changingOffers = true
        tabs.values.forEach { it.forms.revoke() }
        queue {
            try {
                withContext(io) { passwords.setOffersEnabled(enabled) }
            } finally {
                changingOffers = false
                if (active) refreshAutofill()
            }
        }
    }

    var selected by mutableStateOf(initial.selectedTab.takeIf { side.item(it) != null }.orEmpty())
        private set

    var layout by mutableStateOf(core.layout(selected))
        private set

    val media = MobileMedia()
    val selection = TabSelection()
    val paneDrag = PaneDrag()
    var comparing by mutableStateOf<MobileComparison?>(null)
        private set

    private var sheetChanges = 0L
    private var paneChanges = 0L
    private var shownSheet by mutableStateOf<Sheet?>(null)
    var sheet: Sheet?
        get() = shownSheet
        set(value) {
            if (shownSheet?.rename !== value?.rename) shownSheet?.rename?.take()?.close()
            shownSheet = value
            sheetChanges++
        }

    var revealing by mutableStateOf(false)
    var choosingLink by mutableStateOf(false)
    var confirmingDeviceStop by mutableStateOf(false)
    var foreground by mutableStateOf(true)
    var checkingSidebar by mutableStateOf(false)
        private set

    private var notice by mutableStateOf<String?>(null)
    var message: String?
        get() = notice.takeUnless { it == ADDRESS_WARNING && current?.addressUnsaved != true }
        set(value) {
            notice = value
        }

    var wide by mutableStateOf(false)

    /** Too low for more than two panes. Only matters on a wide screen. */
    var short by mutableStateOf(false)
    var folded by mutableStateOf(emptySet<String>())
    val tabs = mutableStateMapOf<String, MobileTab>()
    var replacement by mutableStateOf<MobileTab?>(null)
        private set

    private var savedIcons by mutableStateOf<Map<String, SavedIcon>>(emptyMap())
    private val copies = mutableStateListOf<String>()
    val recovered: List<String>
        get() = recoveredIn(side.spaceId)

    fun recoveredIn(space: String): List<String> = copies.filter {
        tabs[it]?.document?.recoverySpace(core) == space
    }

    fun previousPage(id: String): String? = recovered.lastOrNull { key ->
        val tab = tabs[key]
        tab != null && tab.previous && tab.id == id && tab.alive && tab.failure == null
    }

    private val mutedTabs = mutableSetOf<String>()

    fun toggleMute(id: String): Boolean {
        val page = tabs[id] ?: return false
        if (!page.alive || page.driver?.canMute != true) return false
        val muted = !page.muted
        if (id !in recovered) {
            if (muted) mutedTabs.add(id) else mutedTabs.remove(id)
            replacement?.takeIf { it.id == id }?.mute(muted)
        }
        page.mute(muted)
        return true
    }

    private val choices = mutableMapOf<String, String>()
    private val pending = Channel<suspend () -> Unit>(Channel.UNLIMITED)
    var profileEdits: ProfileEdits? = null
    private val waiting = linkedSetOf<ProfileEdits.Ticket>()
    private var generation = 0L

    // Counts deliberate Space changes. Following a moved page is not one.
    private var spaceChanges = 0L
    private var active = true
    val downloads = MobileDownloads(this, io)
    val imports = MobileImports(this, io, ::queue)
    val localCopy = MobileLocalCopy(this, io, ::queue)
    val reviewing
        get() = imports.showing || localCopy.showing

    val transfers = MobileTransfers(this, io, ::queue)
    val current
        get() = tabs[selected]

    val row
        get() = side.item(selected)

    val panes
        get() = layout?.project(selected, wide, short) ?: listOf(selected)

    val fullscreen
        get() =
            current?.fullscreen?.takeIf { foreground && !side.locked && current?.failure == null }

    val docked
        get() = wide && !prefs.compact && fullscreen == null

    // Serialize local actions and callbacks. The observation of the next
    // revision cannot race a renderer updating its own navigation ID.
    private fun queue(task: suspend () -> Unit) {
        if (active) pending.trySend(task)
    }

    private fun allowed(edit: WindowEdit) =
        !side.locked &&
            (edit.space == null || edit.space == side.spaceId) &&
            (edit.handoff || foreground)

    private fun accept(
        edit: WindowEdit,
        onFailure: () -> Unit = {},
        finish: (String) -> Unit = {},
    ) {
        if (!active || detached() || !allowed(edit)) return
        val owner = profileEdits.takeIf { edit.handoff }
        val ticket = owner?.accept(core, edit)?.also { waiting.add(it) }
        queue {
            fun current() = active && (ticket == null || owner.current(core, ticket))
            val result =
                try {
                    if (ticket != null) {
                        ticket.release(allowed(edit))
                        ticket.result.await() ?: return@queue
                    } else {
                        if (!allowed(edit)) return@queue
                        withContext(io) { edit.write(core) }
                    }
                } catch (e: CancellationException) {
                    throw e
                } catch (e: Exception) {
                    if (current()) onFailure()
                    throw e
                } finally {
                    // A cancelled writer still has to hand its pending tickets to onCleared.
                    if (ticket != null && currentCoroutineContext().isActive) waiting.remove(ticket)
                }
            if (current()) finish(result)
        }
    }

    private fun detached() = profileEdits?.attached(core) == false

    fun finishEdits() {
        val owner = profileEdits ?: return
        if (!active || separate || protectedSpace || waiting.isEmpty() || !owner.attached(core))
            return
        if (core.sidebar().locked) owner.locked(core)
        // Once released, a write may already be running. Include it in the
        // barrier even if the user has since selected another Space.
        val edits = waiting.filter { it.released || (allowed(it.edit) && owner.current(core, it)) }
        if (edits.isEmpty()) return
        waiting.removeAll(edits.toSet())
        val stopped = CompletableDeferred<Unit>()
        val serving = writer
        if (serving == null) stopped.complete(Unit)
        else serving.invokeOnCompletion { stopped.complete(Unit) }
        owner.finish(stopped, edits)
    }

    private suspend fun apply(task: suspend () -> Unit) {
        try {
            task()
        } catch (e: CancellationException) {
            throw e
        } catch (e: LabException) {
            message = e.message ?: "Couldn’t save this edit."
        } catch (_: Exception) {
            message = "Couldn’t save this edit."
        }
        observe()
    }

    init {
        sites?.acquire()
        if (!side.locked) {
            if (siteError)
                message = "Couldn’t open site data on this device. Reopen the app to retry."
            else if (openedSites?.cleared == true)
                message = "Site data cleared as scheduled. Tabs and history stay."
            restoreIcons()
            transfers.refresh()
        }
    }

    fun savedIcon(item: Row) =
        savedIcons[item.id]?.takeIf { it.revision == item.navigationId }?.bitmap

    private fun restoreIcons() {
        queue {
            val saved =
                withContext(io) {
                    core
                        .savedIcons()
                        .mapNotNull { item -> item.restore()?.let { item.tab to it } }
                        .toMap()
                }
            if (active && !side.locked) savedIcons = saved
        }
    }

    fun clearHistory() {
        dismiss()
        queue {
            withContext(io) { core.clearHistory() }
            savedIcons = emptyMap()
        }
    }

    // Change the key before releasing the pages. A crash, a service worker
    // or a late cookie write can then only reach the retired store.
    fun chooseSiteInterval(days: Int) {
        val prior = sites ?: return
        if (!canScheduleClear || !active || side.locked || days !in listOf(0, 1, 7, 30)) return
        queue {
            if (!active || side.locked || sites !== prior || siteDays == days) return@queue
            withContext(io) { core.setMobileSiteInterval(prior.key, days.toUShort()) }
            if (active && !side.locked && sites === prior) siteDays = days
        }
        show(Card.Settings)
    }

    fun clearSites() = replaceSites(remember = sites != null)

    fun keepSitesAfterLock(keep: Boolean) {
        if (!canChoosePersistence || keep == (sites != null)) return
        replaceSites(remember = keep)
    }

    private fun replaceSites(remember: Boolean) {
        if (siteError) return
        val prior = sites
        val scope = sitePartition
        dismiss()
        queue {
            if (!active || side.locked || prior !== sites || scope !== sitePartition) return@queue
            val next =
                if (prior == null && !remember) null
                else
                    withContext(io) {
                        core.changeAndroidSites(prior?.key, remember, profiles)?.let {
                            MobileSites(it)
                        }
                    }
            if (!active || side.locked || prior !== sites || scope !== sitePartition) return@queue
            clearPages()
            scope?.close()
            prior?.release()
            next?.acquire()
            choices.clear()
            sitePartition = scope?.let { MobilePartition(it.id, next, protectedSpace) }
            sites = next
            if (next == null) siteDays = 0
            save()
            message =
                when {
                    prior != null -> "Signed out. Clearing site data…"
                    next != null -> "Chromium can now keep site data in this Space."
                    else -> "Site data cleared."
                }
        }
    }

    suspend fun removeRetiredSites(erase: suspend (MobileSites, Boolean) -> Boolean) {
        val current = sites
        if (!active || side.locked) return
        try {
            val retired = withContext(io) { core.retiredAndroidSites() }
            if (retired.isEmpty()) return
            var pending = false
            for ((key, webview) in retired) {
                if (!active || sites !== current || key == current?.key) return
                val ready = MobileSites.readyToErase(key)
                if (!active || side.locked || sites !== current) return
                if (ready && erase(MobileSites(key, webview), separate)) {
                    if (!active) return
                    withContext(io) { core.finishMobileReset(key) }
                } else pending = true
            }
            if (active && !side.locked && siteError && !pending) {
                val restored = withContext(io) { core.prepareMobileSites(profiles) }
                if (!active || side.locked) return
                val next = restored.key?.let { MobileSites(it) }
                sitePartition?.let {
                    sitePartition = MobilePartition(it.id, next, protectedSpace)
                }
                sites?.release()
                next?.acquire()
                sites = next
                siteDays = restored.clearAfterDays.toInt()
                siteError = false
                message = "Site data is ready. Select a tab to load the page."
                return
            }
            if (active && sites === current)
                message =
                    if (pending)
                        "Site data is no longer in use. Reopen the app to finish removing it."
                    else "Site data cleared."
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            if (active && sites === current)
                message = "Couldn’t remove all site data. Reopen the app to retry."
        }
    }

    private var writer: Job? = null

    fun start(scope: CoroutineScope) {
        if (active && writer == null) writer = scope.launch { serve() }
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    suspend fun serve() {
        while (active && !detached() && currentCoroutineContext().isActive) {
            val next = select {
                pending.onReceiveCatching { it.getOrNull() }
                onTimeout(if (foreground) 16L else 500L) { null }
            }
            if (next != null) apply(next) else if (active && foreground) observe()
        }
    }

    // Do not drain a live writer from another coroutine. An ordered barrier
    // settles all edits queued before a profile switch, including offline ones.
    suspend fun awaitPending(): Boolean {
        val serving = writer
        if (serving == null) {
            drain()
            return active
        }
        val finished = CompletableDeferred<Unit>()
        if (pending.trySend { finished.complete(Unit) }.isFailure) return false
        return select {
            finished.onAwait { true }
            serving.onJoin { false }
        }
    }

    val hasLocalEdits: Boolean
        get() =
            comparing?.pages?.any { it.needsRecovery || it.localResult } == true ||
                downloads.active != null ||
                tabs.values.any {
                    it.needsRecovery || it.localResult || it.recovered || it.uploads.current != null
                }

    suspend fun drain() {
        while (active) apply(pending.tryReceive().getOrNull() ?: break)
        observe()
    }

    private fun followEnginePreferences() {
        for ((id, tab) in tabs) {
            val declined = tab.declinedEngine ?: continue
            val item = side.item(id) ?: continue
            if (localEngine(item.requested, tab.engine) != declined) tab.declinedEngine = null
        }
    }

    /**
     * Reload and address entry stay with a working page after a failed switch. Choosing an engine
     * from the menu still tries it immediately.
     */
    fun reloadEngine(entry: Row): Engine {
        val tab = tabs[entry.id]?.takeIf { it.alive && it.failure == null }
        val target = localEngine(entry.requested, tab?.engine)
        if (tab == null || tab.declinedEngine != target) return target
        return if (tab.engine == Engine.Chromium && !canUseChromium) target else tab.engine
    }

    private fun update(neighbors: List<String> = emptyList(), following: Boolean = false) {
        val space = side.spaceId
        val page = selected.takeIf { following || current?.recovered == false }
        side = core.readSidebar(space, side, page)
        refreshAutofill()
        downloads.refresh()
        followEnginePreferences()
        if (!side.locked && space != side.spaceId) {
            selection.clear()
            if (page != null && row != null) save()
        } else selection.prune(side, folded)
        if (selected !in recovered && row == null) {
            // Reuse a pane that was already on screen. Selecting through
            // select() would load pages that only just came into view.
            val neighbor = neighbors.firstOrNull { side.item(it)?.folder == false }
            if (neighbor != null && core.currentVisit(selected) == null) {
                selected = neighbor
                tabs[neighbor]?.lastUsed = ++generation
                save()
            } else selected = ""
        }
        layout =
            core.visibleLayout(selected, layout?.gridId.orEmpty(), layout?.pair?.tabs.orEmpty())
    }

    /** Counts changes that a screen about the blocker has to show. */
    var filterChanges by mutableIntStateOf(0)
        private set

    private var filtersStale = false
    private var filtersRead = System.nanoTime()

    private suspend fun renewFilters(): Boolean {
        filtersStale = false
        filtersRead = System.nanoTime()
        filterChanges++
        var renewed = true
        val open = tabs.values + listOfNotNull(replacement) + comparing?.pages.orEmpty()
        for (page in open)
            page.filter.renew?.let { renewed = it() && renewed }
        return renewed
    }

    /**
     * Saves a change of the blocker, puts it in use and reloads the page that it was for. None of
     * this needs a network or a list.
     */
    fun changeFilters(page: MobileTab? = null, change: SpaceFilters.() -> Unit) {
        queue {
            val open = (filters.value as? FilterState.Open)?.filters
            if (open == null) {
                message = "The blocker isn’t ready yet. Try again in a moment."
                return@queue
            }
            withContext(io) { open.change() }
            val renewed = withTimeoutOrNull(5_000) { renewFilters() } ?: false
            if (page == null || !page.alive) return@queue
            if (renewed) page.refresh()
            else message = "Your choice is saved. Reload the page to use it."
        }
    }

    private var askedCookies = false

    /** Once, on the first start. The answer stays on this device. */
    suspend fun offerCookieLists() {
        if (separate || askedCookies) return
        val open = filters.first { it != FilterState.Opening } as? FilterState.Open ?: return
        val space = side.spaceId
        val offer =
            withContext(io) {
                runCatching { open.filters.settings(space).offerCookieLists }.getOrDefault(false)
            }
        if (!offer || !active || side.locked || sheet != null || reviewing || !foreground) return
        askedCookies = true
        revealing = false
        show(Card.CookieLists)
    }

    /** The owner asked, so a metered connection and the usual interval don't matter. */
    fun updateLists() {
        val open = (filters.value as? FilterState.Open)?.filters ?: return
        queue {
            withContext(io) { open.update(force = true) }
            filterChanges++
        }
    }

    // Another device can change a rule, and a list can be updated at any time.
    // An engine only notices new rules, so asking too often costs little.
    private fun followFilters() {
        if (tabs.isEmpty()) return
        val waited = System.nanoTime() - filtersRead
        if (waited > 30_000_000_000L || (filtersStale && waited > 500_000_000L)) {
            filtersRead = System.nanoTime()
            filtersStale = false
            queue { withTimeoutOrNull(5_000) { renewFilters() } }
        }
    }

    fun observe() {
        if (!active || detached()) return
        followFilters()
        val history = core.historyRevision()
        if (history != historyRevision) historyRevision = history
        val now = core.revision()
        if (now == revision) return
        revision = now
        filtersStale = true
        val follow = mutableSetOf<String>()
        val switching = replacement?.id
        val visible = panes.toSet()
        // The focus moves to the other half of the pair first, then to a page that is loaded.
        val neighbors =
            if (fullscreen != null) emptyList()
            else
                (layout?.pair?.tabs.orEmpty().filter { it in visible } + visible)
                    .distinct()
                    .filter { it != selected }
                    .sortedByDescending { it in tabs }
        for ((id, tab) in tabs.toMap()) {
            val change = tab.reconcile(core)
            if (change == Change.UNCHANGED) continue
            if (foreground && id in visible && tab.failure == null && tab.document.shouldFollow())
                follow.add(id)
            when (change) {
                Change.UNCHANGED -> Unit
                Change.RETIRE ->
                    if (id in visible && tab.failure == null && tab.document.wasReplaced()) {
                        preserve(id, tab, previous = true)
                    } else discard(id)
                Change.PRESERVE -> preserve(id, tab, following = id in follow)
            }
        }
        val hidden = side.locked
        update(neighbors, following = selected in follow)
        if (!side.locked && follow.isNotEmpty())
            panes
                .filter { it in follow }
                .forEach { id ->
                    stage(id)
                    tabs[id]?.document?.followPeer()
                }
        if (hidden && !side.locked) restoreIcons()
        if (!side.locked && (hidden || transfers.pending.isNotEmpty())) transfers.refresh()
        replacement?.let { candidate ->
            val current = tabs[candidate.id]?.engine
            if (
                candidate.id != selected ||
                    row?.requested?.let { localEngine(it, current) } != candidate.engine
            )
                abortSwitch()
        }
        if (side.locked) {
            profileEdits?.locked(core)
            clearPages()
            sitePartition?.close()
            message = null
        } else if (switching != null && replacement == null) {
            switchInterrupted(switching)
        }
    }

    private fun switchInterrupted(id: String) {
        if (foreground && selected == id && row != null && message == null)
            message = "This tab changed elsewhere. Choose the engine again."
    }

    private fun preserve(
        id: String,
        tab: MobileTab,
        previous: Boolean = false,
        following: Boolean = false,
    ) {
        if (replacement?.id == id) abortSwitch()
        tabs.remove(id)
        val key = "saved-${++generation}"
        tab.recover(previous)
        tabs[key] = tab
        copies.add(key)
        if (following || previous) {
            message =
                if (previous)
                    "This tab changed while you were offline. Your previous page is in Recovered on this device."
                else "Your edits are in Recovered on this device."
            return
        }
        tab.document.recoverySpace(core)?.let { origin ->
            if (choices[origin] == id) choices[origin] = key
        }
        if (selected == id) selected = key
        message = "Your edits are in Recovered on this device."
    }

    private fun discard(id: String) {
        if (replacement?.id == id) abortSwitch()
        copies.remove(id)
        tabs.remove(id)?.destroy()
    }

    // The local view may have moved to Recovered while the prompt was
    // visible. Never close its shared tab or a different page reusing the ID.
    fun stopDevices(grant: DeviceGrant) {
        if (media.grant !== grant) return
        val id = tabs.entries.firstOrNull { it.value === grant.page }?.key ?: return
        discard(id)
        if (selected == id && grant.page.recovered) home()
    }

    fun trim(limit: Int = 8, parked: Boolean = false) {
        if (tabs.size <= limit) return
        tabs.entries
            .filter { (id, tab) ->
                (id !in panes || parked) &&
                    downloads.active?.page !== tab &&
                    media.grant?.page !== tab &&
                    !tab.needsRecovery &&
                    tab.pendingAddresses == 0 &&
                    !tab.localResult &&
                    (!tab.recovered || tab.previous) &&
                    !tab.visible
            }
            .sortedBy { it.value.lastUsed }
            .take(tabs.size - limit)
            .map { it.key }
            .forEach(::discard)
    }

    private fun clearPages() {
        leaveComparison(discard = true)
        paneDrag.end()
        selection.clear()
        abortSwitch()
        downloads.cancel()
        tabs.values.toList().forEach { it.destroy() }
        tabs.clear()
        savedIcons = emptyMap()
        copies.clear()
        mutedTabs.clear()
        imports.clear()
        localCopy.clear()
        transfers.clear()
        sheet = null
        selected = ""
        layout = null
    }

    fun park() {
        comparing?.hide()
        downloads.cancel()
        foreground = false
        unobstruct()
        tabs.values.toList().forEach { it.lifecycle(false, false) }
    }

    fun closePartition() {
        check(separate)
        val serving = writer
        runCatching { core.lock() }
        close()
        if (serving == null) core.close() else serving.invokeOnCompletion { core.close() }
    }

    fun watchSidebar(enabled: Boolean) {
        if (!active) return
        core.setSidebarCheck(enabled)
        checkingSidebar = enabled && core.sidebarCheck()?.active == true
        if (checkingSidebar && !docked) revealing = true
    }

    fun close() {
        if (checkingSidebar && !detached()) watchSidebar(false)
        window = null
        active = false
        writer?.cancel()
        writer = null
        waiting.forEach { it.release(false) }
        waiting.clear()
        pending.cancel()
        clearPages()
        passwords.close()
        sitePartition?.close()
        // Protected Spaces lock on pause and leave the window before onStop.
        sites?.saveCookies()
        sites?.release()
    }

    fun show(kind: Card, id: String = selected, hint: String = "") {
        if (separate && kind in listOf(Card.NewSpace, Card.NewIsolated)) return
        if (!reviewing) {
            current?.links?.reset()
            if (kind == Card.Tab && id in selection.ids) showSelection()
            else if (kind == Card.Rename || kind == Card.RenameSpace) showRename(kind, id)
            else if (kind == Card.Split)
                sheet = splitSource(id)?.let { Sheet(kind, id, split = it) }
            else
                sheet =
                    Sheet(
                        kind,
                        id,
                        hint,
                        space = newTabSpace(kind),
                        pickup = rowPickup(kind, id),
                    )
        }
    }

    // Repeating the shortcut must not move an open New tab sheet along with the page behind it.
    private fun newTabSpace(kind: Card): String? {
        if (kind != Card.New || separate) return null
        return sheet?.takeIf { it.card == Card.New }?.space ?: side.spaceId
    }

    private fun rowPickup(kind: Card, id: String): RowPickup? {
        if (kind !in listOf(Card.Tab, Card.Move, Card.Position)) return null
        val existing =
            sheet?.pickup?.takeIf {
                it.pick.id == id &&
                    ((kind == Card.Move && sheet?.card == Card.Tab) ||
                        (kind == Card.Position && sheet?.card == Card.Move))
            }
        return existing ?: rowPickup(id)
    }

    internal fun rowPickup(id: String): RowPickup? {
        if (side.locked) return null
        val row = side.item(id) ?: return null
        return RowPickup(side.spaceId, row, side.pick(row))
    }

    fun dismiss() {
        if (imports.saving || localCopy.saving) return
        current?.links?.reset()
        if (localCopy.showing) localCopy.clear()
        if (imports.showing) imports.clear()
        if (sheet?.card == Card.Find) current?.driver?.find("", false)
        sheet = null
    }

    private fun unobstruct() {
        paneDrag.end()
        selection.clear()
        current?.exitFullscreen()
        abortSwitch()
        dismiss()
        revealing = false
    }

    private fun save() {
        val changed =
            prefs.copy(
                spaceId = side.spaceId,
                selectedTab = selected.takeIf { it !in recovered }.orEmpty(),
            )
        prefs = changed
        queue { withContext(io) { core.savePreferences(changed) } }
    }

    fun preferences(change: (Preferences) -> Preferences) {
        prefs = change(prefs)
        save()
    }

    fun home() {
        unobstruct()
        selected = ""
        layout = null
        save()
    }

    // Keep the renderer even if the window is parked between a commit and its
    // write. Only the last queued address can describe what is on screen now.
    private suspend fun publishAddress(page: MobileTab, event: LiveDocument.(Session) -> Unit) {
        val unsaved =
            try {
                if (!page.alive || page.recovered || tabs[page.id] !== page) return
                withContext(io) {
                    page.document.event(core)
                    page.document.addressUnsaved()
                }
            } finally {
                page.pendingAddresses--
            }
        if (!active || page.pendingAddresses != 0 || !page.alive || tabs[page.id] !== page) return
        val changed = page.addressUnsaved != unsaved
        page.addressUnsaved = unsaved
        if (changed && page === current) {
            if (unsaved) message = ADDRESS_WARNING
            else if (notice == ADDRESS_WARNING) message = null
        }
    }

    private fun pageFilter() = PageFilter(filters, side.spaceId)

    private fun newPage(row: Row) =
        MobileTab(
                row,
                localEngine(row.requested),
                { page, event ->
                    // A candidate cannot publish anything until it owns the slot.
                    if (tabs[page.id] === page)
                        queue {
                            if (page.alive && !page.recovered)
                                withContext(io) { page.document.event(core) }
                        }
                },
                { source, url -> openPageLink(source, url, null, false) },
                // The presence of page.sites also gates prompts, file access
                // and platform integrations. A saved protected WebView may
                // use its named profile without acquiring those capabilities.
                sites = sites.takeUnless { protectedSpace },
                partition = sitePartition,
                downloads = if (protectedSpace) null else downloads,
                privateContext =
                    if (localEngine(row.requested) == Engine.Gecko) sitePartition?.context
                    else null,
                media = media.takeUnless { separate },
                accessOwner = {
                    active &&
                        foreground &&
                        !side.locked &&
                        !separate &&
                        current === it &&
                        replacement == null
                },
                interaction = { if (protectedSpace && active && foreground) core.protectedInput() },
                writeAddress = { page, event ->
                    if (tabs[page.id] === page) {
                        page.pendingAddresses++
                        queue { publishAddress(page, event) }
                    }
                },
                filter = pageFilter(),
            )
            .also {
                it.document.viewedIn(core, side.spaceId)
                it.forms.scope = {
                    if (comparing == null && !changingOffers) passwords.autofillScope(side.spaceId)
                    else null
                }
                if (row.id in mutedTabs) it.mute(true)
            }

    private fun stage(id: String) {
        if (siteError) {
            message = "Couldn’t open site data on this device. Reopen the app to retry."
            return
        }
        if (id in recovered) return
        val row = side.item(id)?.takeUnless { it.folder } ?: return
        if (id !in tabs) tabs[id] = newPage(row)
        else tabs[id]?.viewedIn(core, side.spaceId)
        tabs[id]?.lastUsed = ++generation
    }

    private fun targetEngine(entry: Row, choice: String?, current: Engine? = null): Engine {
        val requested =
            when {
                choice == null -> entry.requested
                choice != "Inherit" -> choice
                side.essentials.none { it.id == entry.id } && side.spaceEngine != "Inherit" ->
                    side.spaceEngine
                else -> side.globalEngine
            }
        return localEngine(requested, current)
    }

    fun requestEngine(id: String, choice: String) {
        val entry = side.item(id) ?: return
        if (!switchIfNeeded(entry, choice = choice)) action(Action.TAB_ENGINE, id, choice)
    }

    fun reload(id: String = selected) {
        val page = tabs[id]
        if (page == null) {
            select(id)
            return
        }
        val entry = side.item(id)
        if (entry != null && switchIfNeeded(entry)) return
        unobstruct()
        page.refresh()
    }

    // A changed default never reloads a live document by itself. A local
    // reload or address entry offers the new engine without setting an override.
    private fun switchIfNeeded(
        entry: Row,
        choice: String? = null,
        destination: String? = null,
    ): Boolean {
        val old = tabs[entry.id] ?: return false
        if (old.recovered || entry.id != selected) return false
        val engine =
            if (choice == null) reloadEngine(entry) else targetEngine(entry, choice, old.engine)
        if (old.engine == engine) return false
        val request = EngineRequest(entry.id, entry.navigationId, engine, choice, destination)
        unobstruct()
        if (old.needsRecovery || old.localResult)
            sheet = Sheet(Card.ConfirmEngine, entry.id, switch = request)
        else applyEngine(request)
        return true
    }

    fun applyEngine(request: EngineRequest) {
        unobstruct()
        queue {
            observe()
            val entry = row ?: return@queue
            val current = tabs[entry.id]
            if (
                entry.id != request.id ||
                    entry.navigationId != request.revision ||
                    targetEngine(entry, request.choice, current?.engine) != request.engine ||
                    !foreground
            ) {
                switchInterrupted(request.id)
                return@queue
            }
            current?.declinedEngine = null
            if (request.choice != null) {
                withContext(io) { core.perform(Action.TAB_ENGINE, entry.id, request.choice) }
                update()
                if (
                    selected != entry.id ||
                        row?.navigationId != entry.navigationId ||
                        row?.requested?.let { localEngine(it, current?.engine) } != request.engine
                ) {
                    switchInterrupted(request.id)
                    return@queue
                }
            }
            changeEngine(entry.id, request.destination)
        }
    }

    private fun changeEngine(id: String, destination: String? = null) {
        select(id)
        val old = tabs[id] ?: return
        val row = side.item(id) ?: return
        if (old.engine == localEngine(row.requested, old.engine)) return
        if (
            destination == null &&
                (old.failure != null ||
                    (old.driver == null && !old.needsRecovery && !old.localResult))
        ) {
            discard(id)
            stage(id)
        } else {
            val target = destination?.let(::webAddress)
            replacement =
                newPage(
                    if (target == null) row
                    else row.copy(url = target.url, host = target.host, title = target.host)
                )
        }
    }

    fun cancelSwitch() = stopSwitch(suppress = foreground)

    private fun abortSwitch() = stopSwitch(suppress = false)

    private fun stopSwitch(suppress: Boolean) {
        val candidate = replacement ?: return
        if (suppress) {
            val original = tabs[candidate.id]
            val requested = side.item(candidate.id)?.requested
            if (
                original != null &&
                    original.failure == null &&
                    requested != null &&
                    localEngine(requested, original.engine) == candidate.engine
            ) {
                original.declinedEngine = candidate.engine
            }
        }
        replacement = null
        candidate.destroy()
    }

    fun settleSwitch(candidate: MobileTab) {
        queue {
            if (replacement !== candidate) return@queue
            val id = candidate.id
            val original = tabs[id]
            // The sidebar might still show the previous engine preference.
            val requested = core.engineForVisit(id, candidate.openedRevision)
            if (original == null || id != selected || !foreground) {
                abortSwitch()
                return@queue
            }
            if (requested == null || localEngine(requested, original.engine) != candidate.engine) {
                abortSwitch()
                observe()
                switchInterrupted(id)
                return@queue
            }
            if (!candidate.canReplace) {
                stopSwitch(suppress = true)
                message =
                    "Couldn’t open this page in ${candidate.engine}. The original is still open."
                return@queue
            }
            replacement = null
            if (original.needsRecovery || original.localResult) {
                preserve(id, original)
                selected = id
                message = "The original page is in Recovered on this device."
            } else discard(id)
            tabs[id] = candidate
            candidate.lastUsed = ++generation
            val url = candidate.url
            val title = candidate.title
            candidate.pendingAddresses++
            publishAddress(candidate) {
                commit(it, url, true)
                candidate.saveStagedIcon(it)
                title(it, url, title)
                finish(it, true)
            }
        }
    }

    fun select(id: String) {
        if (id !in recovered && side.item(id)?.folder != false) return
        unobstruct()
        selected = id
        layout = core.layout(id)
        panes.forEach(::stage)
        selected = id
        trim()
        save()
    }

    fun focus(id: String) {
        if (id == selected || id !in panes || id !in tabs) return
        paneChanges++
        current?.exitFullscreen()
        abortSwitch()
        selected = id
        if (layout?.pair?.tabs?.contains(id) == false) layout = core.layout(id)
        tabs[id]?.lastUsed = ++generation
        save()
    }

    fun changeSpace(id: String) {
        if (side.spaceId == id) {
            dismiss()
            return
        }
        current?.exitFullscreen()
        abortSwitch()
        dismiss()
        selection.clear()
        spaceChanges++
        choices[side.spaceId] = selected
        side = core.readSidebar(id)
        refreshAutofill()
        downloads.refresh()
        followEnginePreferences()
        selected =
            choices[side.spaceId]?.takeIf { side.item(it) != null || it in recovered }.orEmpty()
        layout = core.layout(selected)
        // The restored page is on screen without going through select(). An
        // Essential must now recover here. A page that is not loaded stays so.
        current?.viewedIn(core, side.spaceId)
        save()
    }

    fun switchTo(match: TabMatch) {
        changeSpace(match.spaceId)
        select(match.id)
    }

    private fun ownsLink(page: MobileTab): Boolean {
        return active &&
            foreground &&
            !side.locked &&
            !revealing &&
            sheet == null &&
            replacement == null &&
            current === page &&
            page.visible &&
            page.focused &&
            page.alive &&
            !page.recovered &&
            page.failure == null &&
            page.questions.current == null &&
            page.uploads.current == null &&
            downloads.active == null &&
            (!protectedSpace || core.protectedActive())
    }

    fun takeLink(link: SiteLink): String? {
        val page = current ?: return null
        val address = page.links.take(link) ?: return null
        if (!ownsLink(page)) return null
        val source = row ?: return null
        return address.takeIf { source.navigationId == core.currentVisit(source.id)?.navigationId }
    }

    fun follow(link: SiteLink, engine: Engine? = null, background: Boolean = false) {
        val page = current ?: return
        val url = takeLink(link) ?: return
        openPageLink(page, url, engine, background)
    }

    private fun openPageLink(page: MobileTab, url: String, engine: Engine?, background: Boolean) {
        if (!ownsLink(page) || (engine == Engine.Chromium && !canUseChromium)) return
        val entry = row ?: return
        val space = side.spaceId
        queue {
            if (!ownsLink(page) || side.spaceId != space || page.id != entry.id) return@queue
            val visit =
                withContext(io) {
                    core.openPageLink(
                        space,
                        entry.id,
                        entry.navigationId,
                        url,
                        engine?.name ?: "Inherit",
                    )
                }
            update()
            if (side.spaceId == space && current === page && foreground && !side.locked) {
                if (background) message = "Saved the tab without loading it."
                else if (sheet == null && !revealing) select(visit.id)
            }
        }
    }

    fun open(value: String, inTab: String = "") {
        val request = address(value, prefs.search)
        if (request == null) {
            message = "Enter a web address or search term."
            return
        }
        val dest = request.url
        val page = tabs[inTab]
        val entry = side.item(inTab)
        val addressSheet = sheet?.takeIf { it.card == Card.Address && it.id == inTab }
        // A retry from the still-open address field is a fresh submission. A
        // stale menu or queued navigate must never recreate a vanished tab.
        if (inTab.isNotEmpty() && entry == null && addressSheet == null) {
            message = "This tab or split changed. Try again."
            return
        }
        val space = side.spaceId
        val engine = page?.driver
        if (entry != null && page?.failure == null && switchIfNeeded(entry, destination = dest))
            return
        unobstruct()
        if (
            entry != null &&
                page != null &&
                !page.recovered &&
                page.failure == null &&
                engine != null
        ) {
            page.localAction()
            engine.go(dest)
            return
        }
        saveAddress(space, dest, entry, addressSheet?.copy(hint = value))
    }

    /** Open an address from New tab in the Space where that sheet was opened. */
    fun openNew(value: String, request: Sheet) {
        val space = request.space ?: side.spaceId
        val dest = address(value, prefs.search)?.url
        if (dest == null) {
            message = "Enter a web address or search term."
            return
        }
        if (request.space != null && side.spaces.none { it.id == space }) {
            message = "This Space is no longer available."
            return
        }
        unobstruct()
        saveAddress(space, dest, null, request.copy(hint = value))
    }

    private fun saveAddress(space: String, dest: String, entry: Row?, editor: Sheet?) {
        val changes = spaceChanges
        val sheets = sheetChanges
        val selection = selected
        fun stillCurrent() =
            active &&
                foreground &&
                !side.locked &&
                sheet == null &&
                sheetChanges == sheets &&
                spaceChanges == changes &&
                selected == selection

        fun restoreEditor() {
            if (
                editor != null &&
                    stillCurrent() &&
                    runCatching {
                            !core.sidebar().locked && (!protectedSpace || core.protectedActive())
                        }
                        .getOrDefault(false)
            )
                sheet = editor
        }

        val edit =
            if (entry == null) WindowEdit.NewTab(space, dest)
            else WindowEdit.Navigate(entry.id, entry.navigationId, dest)
        accept(edit, onFailure = ::restoreEditor) { id ->
            val focus = editor == null || stillCurrent()
            if (entry != null) discard(entry.id)
            update()
            if (side.locked) return@accept
            if (!focus) {
                // A later gesture owns the editor and focus. A visible split pane can
                // still show its new document without taking either one.
                if (active && foreground && entry != null && entry.id in panes) stage(entry.id)
                return@accept
            }
            // The page behind New tab may have taken the sidebar elsewhere.
            if (editor?.card == Card.New && side.spaceId != space) changeSpace(space)
            if (side.spaceId == space) select(id)
        }
    }

    fun keep(url: String, space: String, folder: String) {
        if (space.isBlank() || webAddress(url) == null) return
        queue {
            val visit = withContext(io) { core.openInFolder(space, folder, url) }
            changeSpace(space)
            update()
            folded = emptySet()
            select(visit.id)
        }
    }

    fun reopenAddress(id: String) {
        val tab = tabs[id]?.takeIf { it.recovered && it.canReplace } ?: return
        val space = side.spaceId
        val url = tab.url
        if (id !in recovered) return
        unobstruct()
        queue {
            if (tabs[id] !== tab || !tab.canReplace || tab.url != url || side.spaceId != space)
                return@queue
            val visit = withContext(io) { tab.document.reopenAddress(core, space, url) }
            update()
            if (side.spaceId == space) select(visit.id)
        }
    }

    private fun canReview(choice: EditReview) =
        active && foreground && !side.locked && choice.space == side.spaceId

    fun reviewEdit(choice: EditReview) {
        if (sheet?.card == Card.EditReviews && canReview(choice))
            sheet = Sheet(Card.ResolveEdit, review = choice)
    }

    fun resolveEdit(choice: EditReview, useMine: Boolean) {
        if (sheet?.card != Card.ResolveEdit || sheet?.review !== choice || !canReview(choice))
            return
        dismiss()
        queue {
            if (!canReview(choice)) return@queue
            try {
                withContext(io) { core.resolveEdit(choice, useMine) }
                if (canReview(choice))
                    message =
                        if (useMine) "Your change is ready to sync."
                        else "Kept the current version."
            } catch (_: LabException.Changed) {
                if (canReview(choice))
                    message = "This choice is out of date. Open Sync to review the latest changes."
            }
        }
    }

    fun restore(token: String? = null) {
        val space = side.spaceId
        dismiss()
        val changes = spaceChanges
        val sheets = sheetChanges
        // A close just ahead of Undo can change selected as it finishes.
        // Only a later gesture should prevent the restored tab taking focus.
        val focused = paneChanges
        accept(WindowEdit.Restore(space, token)) { id ->
            observe()
            if (
                foreground &&
                    !side.locked &&
                    side.spaceId == space &&
                    spaceChanges == changes &&
                    sheetChanges == sheets &&
                    paneChanges == focused
            )
                select(id)
        }
    }

    fun reviewSelection(batch: TabBatch) {
        val origin = sheet ?: return
        if (origin.card != Card.Selected || origin.batch != batch) return
        queue {
            if (sheet !== origin) return@queue
            val review = withContext(io) { core.reviewClose(batch.space, batch.tabs) }
            if (sheet === origin && foreground && batch.current(side)) {
                sheet = Sheet(Card.ConfirmClose, close = review)
            }
        }
    }

    fun closeSelection(review: CloseReview) {
        if (sheet?.close != review || side.locked || review.space != side.spaceId) return
        dismiss()
        val space = review.space
        if (!separate) review.picks.forEach { tabs[it.id]?.finishVisit() }
        accept(WindowEdit.CloseSelection(review)) {
            // Reconciliation keeps drafts and prunes the closed tabs from the selection.
            observe()
            if (!side.locked && space == side.spaceId) save()
        }
    }

    fun closeTab(id: String, confirm: Boolean = true) {
        val row = side.item(id)
        if (confirm && (tabs[id]?.needsRecovery == true || row?.folder == true)) {
            show(Card.Close, id)
            return
        }
        dismiss()
        if (id in recovered) {
            discard(id)
            if (selected == id) home()
            return
        }
        if (row == null) return
        val companion = layout?.panes?.firstOrNull { it.tab != id && it.tab in tabs }?.tab
        if (!separate) tabs[id]?.finishVisit()
        accept(WindowEdit.Close(id, row.folder)) {
            discard(id)
            if (selected == id) selected = companion.orEmpty()
            update()
            save()
        }
    }

    fun createFolder(parent: String, title: String, picks: List<TabPick> = emptyList()) {
        val space = side.spaceId
        val destination = if (parent == space) "" else parent
        acceptPlacement(WindowEdit.Folder(space, destination, title, picks))
    }

    fun splitSelected(batch: TabBatch, stacked: Boolean) {
        if (!foreground) return
        val ids = batch.ids.toSet()
        acceptPlacement(WindowEdit.SplitSelected(batch.space, batch.tabs, stacked)) { first ->
            val focus = selected.takeIf { it in ids } ?: first
            if (foreground) select(focus)
        }
    }

    fun dropOnPane(batch: TabBatch, pane: PaneTarget, revision: String?) {
        if (!foreground) return
        val previous = selected
        val added = batch.tabs.first { it.id != pane.tab.id }.id
        val edit = WindowEdit.SplitAt(batch.space, batch.tabs, pane.tab, revision, pane.edge)
        acceptPlacement(edit) { target ->
            if (foreground && selected == previous) select(if (wide) target else added)
        }
    }

    private fun acceptPlacement(edit: WindowEdit, finish: (String) -> Unit = ::revealRow) {
        val space = edit.space
        if (space != side.spaceId || side.locked) return
        dismiss()
        accept(edit) { id ->
            update()
            if (space == side.spaceId && !side.locked) {
                selection.clear()
                finish(id)
            }
        }
    }

    private fun revealRow(id: String) {
        if (folded.isNotEmpty()) {
            val rows = side.rows.associateBy { it.id }
            var parent = rows[id]?.parentId
            val reveal = mutableSetOf<String>()
            while (!parent.isNullOrEmpty() && reveal.add(parent)) parent = rows[parent]?.parentId
            folded -= reveal
        }
    }

    fun place(batch: TabBatch, placement: DropTarget, anchor: String) {
        acceptPlacement(WindowEdit.PlaceTabs(batch.space, batch.tabs, placement, anchor))
    }

    fun place(item: TabPick, space: String, placement: DropTarget, anchor: String) {
        acceptPlacement(WindowEdit.PlaceRow(space, item, placement, anchor))
    }

    // Menu moves keep the marked tabs and folded folders. observe() follows the selected page.
    fun move(item: TabPick, space: String, placement: DropTarget, anchor: String = "") {
        dismiss()
        accept(WindowEdit.PlaceRow(space, item, placement, anchor))
    }

    fun moveRelative(space: String, action: Action, item: String, position: String) {
        dismiss()
        accept(WindowEdit.MoveRelative(space, action, item, position))
    }

    fun mutate(block: Session.() -> Unit) {
        dismiss()
        queue { withContext(io) { core.block() } }
    }

    fun hideSession() {
        dismiss()
        accept(WindowEdit.Hide)
    }

    fun unlock() {
        profileEdits?.locked(core)
        mutate { this.unlock() }
    }

    fun action(action: Action, id: String = selected, value: String = "") {
        dismiss()
        if (action == Action.RENAME) return rename(id, value, isSpace = false)
        queue {
            withContext(io) { core.perform(action, id, value) }
            if (action == Action.TAB_ENGINE) tabs[id]?.declinedEngine = null
            update()
            if (action == Action.TAB_ENGINE && id == selected) changeEngine(id)
        }
    }

    fun createSpace(name: String) {
        dismiss()
        accept(WindowEdit.NewSpace(name)) { changeSpace(it) }
    }

    fun renameSpace(id: String, title: String) {
        dismiss()
        rename(id, title, isSpace = true)
    }

    private fun beginRename(id: String, isSpace: Boolean): RenameTicket? {
        if (!active || detached() || side.locked) return null
        return try {
            core.beginRename(isSpace, id)
        } catch (e: LabException) {
            dismiss()
            message = e.message ?: "Couldn’t save this edit."
            observe()
            null
        }
    }

    private fun showRename(kind: Card, id: String) {
        if (!foreground) return
        val isSpace = kind == Card.RenameSpace
        val ticket = beginRename(id, isSpace) ?: return
        // Refresh after taking the ticket so the field never starts from an older sidebar.
        observe()
        val name =
            if (isSpace) side.spaces.firstOrNull { it.id == id }?.name else side.item(id)?.title
        if (name == null) {
            ticket.close()
            dismiss()
            return
        }
        sheet = Sheet(kind, id, name, rename = RenameDraft(ticket))
    }

    fun submitRename(editor: Sheet, title: String) {
        if (sheet !== editor || !foreground) return
        if (!active || detached() || side.locked) return dismiss()
        val ticket = editor.rename?.take() ?: return
        dismiss()
        rename(editor.id, title, editor.card == Card.RenameSpace, ticket)
    }

    private fun rename(
        id: String,
        title: String,
        isSpace: Boolean,
        ticket: RenameTicket? = beginRename(id, isSpace),
    ) {
        if (ticket == null) return
        accept(WindowEdit.Rename(ticket, id, title)) { if (!isSpace) update() }
    }

    fun comparison(id: String): Engine? {
        if (!canUseChromium) return null
        val row = side.rows.firstOrNull { it.id == id } ?: return null
        val tab = tabs[id] ?: return null
        if (replacement?.id == id) return null
        if (
            !tab.alive ||
                tab.recovered ||
                tab.localResult ||
                tab.url != row.url ||
                tab.failure != null
        )
            return null
        return if (tab.engine == Engine.Gecko) Engine.Chromium else Engine.Gecko
    }

    fun canLink(id: String) =
        !separate &&
            !side.locked &&
            comparison(id) != null &&
            tabs[id]?.canReplace == true &&
            tabs[id]?.activeOrigin != null

    fun startComparison(prompt: Sheet, lead: Engine) {
        fun source(): Row? =
            side.item(prompt.id)?.takeIf {
                active &&
                    prompt.card == Card.LinkedComparison &&
                    sheet === prompt &&
                    foreground &&
                    comparing == null &&
                    canLink(prompt.id) &&
                    it.navigationId == prompt.hint
            }
        queue {
            val row = source()
            val store = sites
            if (row == null || store == null) {
                if (sheet === prompt) {
                    dismiss()
                    message = "The tab changed. Open the comparison again."
                }
                return@queue
            }
            unobstruct()
            tabs.values.toList().forEach { it.lifecycle(false, false) }
            comparing = MobileComparison(row, lead, store, filter = ::pageFilter)
        }
    }

    private fun canKeepComparing(pair: MobileComparison) =
        active &&
            foreground &&
            comparing === pair &&
            !side.locked &&
            !separate &&
            !pair.closed &&
            canUseChromium

    fun retryComparisonPage(pair: MobileComparison, page: MobileTab) {
        queue { if (canKeepComparing(pair)) pair.retry(page) }
    }

    fun restartComparison(pair: MobileComparison) {
        queue {
            val store = sites
            if (!canKeepComparing(pair) || !pair.restarting || store == null) return@queue
            comparing = MobileComparison(
                    pair.row,
                    pair.engines[pair.leader],
                    store,
                    filter = ::pageFilter,
                )
            pair.close()
        }
    }

    fun leaveComparison(discard: Boolean = false) {
        val pair = comparing ?: return
        if (!discard && !pair.requestClose()) return
        comparing = null
        pair.close()
    }

    fun compare(id: String) {
        val engine = comparison(id) ?: return
        val source = side.item(id) ?: return
        val space = side.spaceId
        dismiss()
        queue {
            if (comparison(id) != engine || side.spaceId != space) return@queue
            val copy =
                withContext(io) {
                    core.compareTab(id, source.navigationId, engine.name, false)
                }
            update()
            if (side.spaceId == space) select(copy.id)
        }
    }

    fun resizeDivider(
        space: String,
        grid: String,
        revision: String,
        divider: String,
        percent: UByte,
        stacked: Boolean,
    ) {
        if (!foreground || space != side.spaceId || layout?.gridId != grid) return
        dismiss()
        accept(WindowEdit.ResizeDivider(space, grid, revision, divider, percent, stacked))
    }

    fun swapPane(space: String, tab: String, grid: String, revision: String) {
        if (!foreground || space != side.spaceId || side.item(tab)?.gridId != grid) return
        dismiss()
        accept(WindowEdit.SwapPane(space, tab, grid, revision))
    }

    fun detachPane(space: String, tab: String, grid: String, revision: String) {
        if (
            !foreground || space != side.spaceId || grid.isEmpty() || side.item(tab)?.gridId != grid
        )
            return
        acceptPlacement(WindowEdit.DetachPane(space, tab, grid, revision)) {}
    }

    fun removeSplit(space: String, grid: String, revision: String) {
        if (
            !foreground ||
                space != side.spaceId ||
                grid.isEmpty() ||
                side.rows.none { it.split && it.gridId == grid }
        )
            return
        acceptPlacement(WindowEdit.RemoveSplit(space, grid, revision)) {}
    }

    fun split(
        space: String,
        first: TabPick,
        second: TabPick,
        stacked: Boolean = false,
        revision: String? = null,
    ) {
        if (
            !active ||
                detached() ||
                !foreground ||
                side.locked ||
                space != side.spaceId ||
                first.id == second.id
        )
            return
        val source = side.rows.firstOrNull { !it.folder && it.id == first.id }
        val partner = side.rows.firstOrNull { !it.folder && !it.split && it.id == second.id }
        if (
            source?.positionId != first.positionId ||
                source.split != (revision != null) ||
                partner?.positionId != second.positionId
        ) {
            dismiss()
            message = "This tab or split changed. Try again."
            return
        }
        dismiss()
        val previous = selected
        val changes = spaceChanges
        val sheets = sheetChanges
        val focused = paneChanges
        val edge = if (stacked) SplitEdge.BOTTOM else SplitEdge.RIGHT
        accept(WindowEdit.SplitAt(space, listOf(second), first, revision, edge)) { target ->
            update()
            if (
                foreground &&
                    !side.locked &&
                    side.spaceId == space &&
                    selected == previous &&
                    spaceChanges == changes &&
                    sheetChanges == sheets &&
                    paneChanges == focused
            )
                select(target)
        }
    }

    private fun splitSource(id: String): SplitSource? {
        if (!active || detached() || !foreground || side.locked) return null
        val row = side.rows.firstOrNull { !it.folder && it.id == id } ?: return null
        val revision =
            if (!row.split) null
            else
                (layout?.takeIf { it.gridId == row.gridId }
                        ?: core.layout(id)?.takeIf { it.gridId == row.gridId }
                        ?: return null)
                    .revision
        return SplitSource(side.spaceId, row.pick(), revision)
    }

    fun split(first: String, second: String, stacked: Boolean = false) {
        val origin = splitSource(first) ?: return
        val partner = side.rows.firstOrNull { !it.folder && !it.split && it.id == second } ?: return
        split(origin.space, origin.tab, partner.pick(), stacked, origin.revision)
    }

    fun collapse(id: String) {
        folded = if (id in folded) folded - id else folded + id
        selection.prune(side, folded)
    }

    fun back(): Boolean {
        when {
            comparing != null -> leaveComparison()
            current?.fullscreen != null -> current?.exitFullscreen()
            current?.links?.current != null -> current?.links?.reset()
            sheet != null -> dismiss()
            selection.enabled -> selection.clear()
            revealing -> revealing = false
            replacement != null -> cancelSwitch()
            current?.back == true -> current?.travel(false)
            selected.isNotEmpty() -> home()
            else -> return false
        }
        return true
    }
}
