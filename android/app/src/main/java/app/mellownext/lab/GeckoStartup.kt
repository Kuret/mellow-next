package app.mellownext.lab

import androidx.compose.runtime.snapshotFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeoutOrNull

internal enum class GeckoProtection {
    Checking,
    Unavailable,
    Ready,
}

internal fun geckoProtection(
    inspected: Boolean,
    failed: Boolean,
    enabled: Boolean,
    ready: Boolean,
): GeckoProtection =
    when {
        failed -> GeckoProtection.Unavailable
        !inspected || (enabled && !ready) -> GeckoProtection.Checking
        else -> GeckoProtection.Ready
    }

// onReady means Gecko started the extension. uBlock Origin decides how
// to suspend requests until its lists finish loading.
internal suspend fun awaitGeckoProtection(
    timeout: Long = 15_000L,
    state: () -> GeckoProtection,
): Boolean =
    withTimeoutOrNull(timeout) {
        snapshotFlow(state).first { it != GeckoProtection.Checking }
    } == GeckoProtection.Ready

/** A session can have a display long before it may issue its first request. */
internal class GeckoFirstLoad(initial: String, private val submit: (String) -> Unit) {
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
