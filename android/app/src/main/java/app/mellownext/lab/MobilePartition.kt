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
internal class MobilePartition(val id: String, val profile: String) {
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
        if (closed || opening || current !== root || root.side.locked) return
        val live = id?.let { key -> states.firstOrNull { it.partition?.id == key } }
        if (live != null) {
            switchTo(live)
            return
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
                    BrowserState(session, profiles = chromium)
                }
            if (closed || root.core.sidebar().locked || child.side.locked) {
                child.close()
                return
            }
            states.add(child)
            scope?.let(child::start)
            opened = null
            switchTo(child)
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
