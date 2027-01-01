package app.mellownext.lab

import androidx.compose.runtime.*
import app.mellownext.core.Session
import app.mellownext.core.SpaceChoice
import app.mellownext.core.SpaceKind
import java.util.UUID
import kotlinx.coroutines.*

/** Never choose an engine store using a Space name or an ID supplied by another device. */
internal class MobileSites(
    val key: String,
    val webViewPossible: Boolean = true,
    val testing: Boolean = false,
) {
    private val token = UUID.fromString(key).toString().replace("-", "")
    val webView = if (testing) "MellowCompare$token" else "MellowSites$token"
    val gecko = if (testing) "compare-$token" else "mellow-$token"

    // A replacement Activity can acquire the same profile before the
    // previous window has released its renderers. Only retain use counts.
    private var held = false
    private var flush: (() -> Unit)? = null
    var cookieWrite: Deferred<Boolean>? = null
        private set

    // Only the manager of the profile the WebView actually opened. A tab
    // can go away before onStop, and looking up an old profile can revive it.
    fun bindCookies(name: String, save: () -> Unit) {
        check(name == webView)
        if (held && webViewPossible && !testing) flush = save
    }

    fun saveCookies(): Deferred<Boolean>? =
        synchronized(users) {
            val save = flush ?: return null
            val previous = writes[key]
            // A cookie can change while a previous stop is writing. Queue
            // this save after it, even across a lock and rapid reopen.
            val job = writer.async {
                previous?.join()
                runCatching { save() }.isSuccess
            }
            cookieWrite = job
            writes[key] = job
            val name = key
            job.invokeOnCompletion { synchronized(users) { writes.remove(name, job) } }
            job
        }

    fun acquire() =
        synchronized(users) {
            check(!held)
            users[key] = users.getOrDefault(key, 0) + 1
            held = true
        }

    fun release() =
        synchronized(users) {
            if (!held) return@synchronized
            held = false
            flush = null
            val count = users.getValue(key)
            if (count == 1) users.remove(key) else users[key] = count - 1
            Unit
        }

    companion object {
        private val users = mutableMapOf<String, Int>()

        // A flush may outlive the Activity and even a lock and reopen of
        // the same store. Only pending work is retained across windows.
        private val writer = CoroutineScope(Dispatchers.IO)
        private val writes = mutableMapOf<String, Deferred<Boolean>>()

        suspend fun readyToErase(key: String): Boolean {
            val saving =
                synchronized(users) {
                    if (key in users) return false
                    writes[key]
                }
            if (saving != null && withTimeoutOrNull(10_000) { saving.join() } == null) return false
            return synchronized(users) { key !in users && writes[key]?.isActive != true }
        }
    }
}

// A WebView service worker can outlive every tab. The network callback
// holds only this grant, never a tab, a Space id or the browser session.
internal class WorkerNetwork(private val protectedSpace: Boolean) {
    @Volatile private var locked = false
    val blocked
        get() = protectedSpace || locked

    private var stop: (() -> Unit)? = null

    // All tabs share one service worker controller per named profile.
    fun bind(stopLoading: () -> Unit) {
        check(!locked)
        stop = stopLoading
    }

    fun lock() {
        locked = true
        val stopLoading = stop
        stop = null
        // The client continues to deny new requests even if the old
        // provider has gone away before it can apply this preference.
        runCatching { stopLoading?.invoke() }
    }
}

/** One private GeckoView context per unlocked isolated Space. */
internal class MobilePartition(
    val id: String,
    val store: MobileSites?,
    val protectedSpace: Boolean = false,
) {
    val profile = store?.webView

    val context = "isolated-" + UUID.randomUUID()
    val workers = WorkerNetwork(protectedSpace)
    private var keeper: AutoCloseable? = null
    private var closed = false

    // A renderer can be removed at any time, including on memory pressure.
    // The Space owns this lifetime even when its last page goes away.
    fun keepGecko(open: (String) -> AutoCloseable) {
        check(!closed)
        if (keeper != null) return
        val owner = open(context)
        if (closed) owner.close() else keeper = owner
    }

    fun close() {
        if (closed) return
        closed = true
        workers.lock()
        val owner = keeper
        keeper = null
        owner?.close()
    }
}

/**
 * Park the whole state, including live drafts, rather than passing IDs between sessions. Only
 * explicitly activated tabs acquire a renderer.
 */
internal class BrowserPartitions(
    val root: BrowserState,
    private val scope: CoroutineScope? = null,
    private val filters: Filters? = null,
) {
    init {
        filters?.let { root.filters = it.connect(root.core) }
        root.window = this
        scope?.let(root::start)
    }

    val states = mutableStateListOf(root)
    // Reviewing a folder or an import must never put the destination on
    // the Space strip. Names and Home tab IDs belong to a single Session.
    private val entered = mutableStateListOf<String>()
    var current by mutableStateOf(root)
        private set

    private var closed = false
    private var opening = false

    suspend fun saveCookies(): List<MobileSites> {
        // Start every save before suspending. The Activity can go away
        // while a profile is still writing its cookies.
        val jobs = states.mapNotNull { state ->
            val sites = state.sites ?: return@mapNotNull null
            sites.saveCookies()?.let { sites to it }
        }
        return jobs.mapNotNull { (sites, saved) -> if (saved.await()) sites else null }
    }

    suspend fun open(id: String?, name: String, chromium: Boolean) {
        if (current !== root) return
        val child = load(id, name, chromium) ?: return
        if (current === root) switchTo(child)
    }

    // Reading folder choices must not change which page is live or load a site.
    suspend fun reviewIsolated(id: String): BrowserState? = load(id, "", root.canUseChromium)

    fun chooseForLink(source: BrowserState, destination: BrowserState): Boolean {
        if (
            closed ||
                opening ||
                current !== source ||
                !source.foreground ||
                destination !in states ||
                source.side.locked ||
                root.core.sidebar().locked ||
                destination.core.sidebar().locked
        )
            return false
        if (destination !== source) switchTo(destination)
        return true
    }

    private suspend fun load(id: String?, name: String, chromium: Boolean): BrowserState? {
        if (closed || opening || root.side.locked) return null
        if (id != null)
            states
                .firstOrNull { it.partition?.id == id }
                ?.let {
                    return it
                }
        opening = true
        var opened: Session? = null
        try {
            val child =
                withContext(Dispatchers.IO) {
                    val session =
                        if (id == null) root.core.createIsolated(name)
                        else root.core.openIsolated(id)
                    opened = session
                    check(session.isolatedId() != null && !session.isProtected())
                    BrowserState(session, profiles = chromium).also { it.foreground = false }
                }
            if (closed || root.core.sidebar().locked || child.side.locked) {
                child.close()
                return null
            }
            filters?.let { child.filters = it.connect(child.core) }
            child.window = this
            states.add(child)
            scope?.let(child::start)
            opened = null
            return child
        } finally {
            opened?.close()
            opening = false
        }
    }

    fun main() {
        if (!closed && current !== root) switchTo(root)
    }

    fun spaces(): List<SpaceChoice> {
        if (closed) return emptyList()
        return root.core.openSpaces(entered.toList())
    }

    fun choose(source: BrowserState, space: SpaceChoice): Boolean {
        if (closed || opening || source !== current || source.reviewing || root.side.locked)
            return false
        if (spaces().none { it.id == space.id && it.kind == space.kind }) return false
        val target =
            when (space.kind) {
                SpaceKind.ORDINARY -> root
                else -> states.firstOrNull { it.sitePartition?.id == space.id } ?: return false
            }
        if (target.protectedSpace && !target.core.protectedInput()) {
            lock(target)
            return false
        }
        if (target !== current) switchTo(target, keepSidebar = true)
        if (target === root) target.changeSpace(space.id) else target.dismiss()
        return true
    }

    fun protectedState(id: String, reviewingLink: Boolean): BrowserState? {
        val state =
            states.firstOrNull { it.protectedSpace && it.sitePartition?.id == id } ?: return null
        return state.takeIf {
            if (reviewingLink) it.core.protectedActive() else it.core.protectedInput()
        }
    }

    // Only the foreground window that collected the password can take
    // ownership. The caller releases an unused grant on cancellation.
    fun enterProtected(source: BrowserState, next: BrowserState): Boolean {
        if (
            closed ||
                opening ||
                source !== current ||
                !source.foreground ||
                root.core.sidebar().locked ||
                !next.protectedSpace ||
                !next.core.protectedActive()
        )
            return false
        val id = next.sitePartition?.id ?: return false
        if (next !in states) {
            if (
                next.window != null ||
                    states.any { it.sitePartition?.id == id } ||
                    root.core.protectedSpaces().none { it.id == id }
            )
                return false
            filters?.let { next.filters = it.connect(next.core) }
            next.window = this
            states.add(next)
            scope?.let(next::start)
        }
        if (next !== current) switchTo(next)
        return true
    }

    fun lock(state: BrowserState) {
        if (state === root || state !in states) return
        if (current === state) switchTo(root)
        state.sitePartition?.let { entered.remove(it.id) }
        states.remove(state)
        // Closing its pages makes Gecko forget the rules of this Space.
        state.closePartition()
        filters?.disconnect(state.core)
    }

    fun secureWindow() = states.any { it.protectedSpace }

    fun expireProtected(force: Boolean, visible: Boolean = false) {
        for (state in states.filter { it.protectedSpace }) {
            val displaying =
                visible &&
                    state === current &&
                    state.foreground &&
                    state.panes.any { id ->
                        state.tabs[id]?.let { it.visible && it.failure == null } == true
                    }
            if (force || !state.core.protectedDisplay(displaying)) lock(state)
        }
    }

    private fun switchTo(next: BrowserState, keepSidebar: Boolean = false) {
        val previous = current
        val revealed = keepSidebar && previous.revealing
        previous.park()
        next.sitePartition?.let { if (it.id !in entered) entered.add(it.id) }
        next.revealing = revealed
        next.observe()
        next.foreground = true
        current = next
        // Discard only idle, clean tabs, even under pressure.
        trim(8)
    }

    fun hasParkedEdits() = states.any { state ->
        state !== current && state.hasLocalEdits
    }

    suspend fun prepareSwitch(): Boolean {
        if (closed || opening || current !== root) return false
        for (window in states.toList()) if (!window.awaitPending()) return false
        root.profileEdits?.awaitFinished()
        root.observe()
        return !closed &&
            current === root &&
            !root.side.locked &&
            !root.hasLocalEdits &&
            !hasParkedEdits()
    }

    fun trim(limit: Int) {
        var excess = states.sumOf { it.tabs.size } - limit
        for (state in states.sortedBy { it === current }) {
            if (excess <= 0) break
            val before = state.tabs.size
            state.trim((before - excess).coerceAtLeast(0), parked = state !== current)
            excess -= before - state.tabs.size
        }
    }

    fun clearIsolated() {
        main()
        for (state in states.drop(1)) lock(state)
    }

    fun close() {
        clearIsolated()
        closed = true
        root.close()
        filters?.disconnect(root.core)
    }
}
