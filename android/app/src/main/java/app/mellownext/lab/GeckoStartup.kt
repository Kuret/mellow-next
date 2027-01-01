package app.mellownext.lab

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.withTimeoutOrNull

internal enum class GeckoProtection {
    Checking,
    Unavailable,
    Ready,
}

/** A page waits here until Gecko confirmed the rules of its Space. */
internal suspend fun awaitGeckoProtection(
    changes: Flow<*>,
    timeout: Long = 15_000L,
    state: () -> GeckoProtection,
): Boolean =
    withTimeoutOrNull(timeout) {
        changes.map { state() }.first { it != GeckoProtection.Checking }
    } == GeckoProtection.Ready

/** A session can have a display long before it may issue its first request. */
internal class FirstLoad(initial: String, private val submit: (String) -> Unit) {
    private var allowed = false
    private var pending: String? = initial
    private var sent = false

    fun allow() {
        if (allowed) return
        allowed = true
        pending?.let(::go)
    }

    fun go(url: String) {
        if (!allowed) {
            pending = url
            return
        }
        pending = null
        sent = true
        submit(url)
    }

    fun stop() {
        pending = null
    }

    fun reload(url: String, refresh: () -> Unit) {
        if (sent) refresh() else go(pending ?: url)
    }
}

internal const val FORMER_BLOCKER = "uBlock0@raymondhill.net"

internal interface GeckoAddons {
    /** True while Gecko has this add-on and would run it. */
    suspend fun runs(id: String): Boolean

    suspend fun remove(id: String)

    suspend fun disable(id: String)

    /** Loads the blocker that is part of this app. It connects by itself. */
    suspend fun start()
}

/**
 * An earlier version could install uBlock Origin. Two blockers would hide each other's mistakes and
 * the site switch would only reach one of them, so no page loads until the add-on is gone.
 */
internal suspend fun startBlocker(addons: GeckoAddons): Boolean {
    suspend fun attempt(change: suspend (String) -> Unit) {
        withTimeoutOrNull(10_000) { runCatching { change(FORMER_BLOCKER) } }
    }
    if (addons.runs(FORMER_BLOCKER)) {
        attempt(addons::remove)
        if (addons.runs(FORMER_BLOCKER)) attempt(addons::disable)
        if (addons.runs(FORMER_BLOCKER)) return false
    }
    addons.start()
    return true
}
