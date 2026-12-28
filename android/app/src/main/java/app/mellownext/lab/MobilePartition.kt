package app.mellownext.lab

import androidx.compose.runtime.*
import app.mellownext.core.Session
import java.util.UUID
import kotlinx.coroutines.*

/** Never choose an engine store using a Space name or an ID supplied by another device. */
internal class MobileSites(key: String) {
    private val token = UUID.fromString(key).toString().replace("-", "")
    val webView = "MellowSites$token"
    val gecko = "mellow-$token"
}

/** Private GeckoView storage is shared only by isolated tabs in this window. */
internal class MobilePartition(val id: String, val profile: String?) {
    val context = "isolated-" + UUID.randomUUID()
    var erase: (() -> Unit)? = null

    fun close() {
        val clear = erase
        erase = null
        clear?.invoke()
    }
}

/**
 * Park the whole state, including live drafts, rather than passing IDs between sessions. Only
 * explicitly activated tabs acquire a renderer.
 */
internal class BrowserPartitions(
    val root: BrowserState,
    private val scope: CoroutineScope? = null,
) {
    init {
        scope?.let(root::start)
    }

    val states = mutableStateListOf(root)
    var current by mutableStateOf(root)
        private set

    private var closed = false
    private var opening = false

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

    private fun switchTo(next: BrowserState) {
        val previous = current
        previous.park()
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
        for (state in states.drop(1)) {
            state.close()
            state.core.close()
        }
        states.removeAll { it !== root }
    }

    fun close() {
        closed = true
        clearIsolated()
        root.close()
    }
}
