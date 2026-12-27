package app.mellownext.lab

import androidx.compose.runtime.*
import app.mellownext.core.*
import kotlinx.coroutines.*

/** Holds the review across a configuration change, never in the saved state or an Intent. */
internal class MobileLocalCopy(
    private val state: BrowserState,
    private val io: CoroutineDispatcher,
    private val queue: (suspend () -> Unit) -> Unit,
) {
    var choices by mutableStateOf<LocalIndex?>(null)
        private set

    var review by mutableStateOf<LocalReview?>(null)
        private set

    var saving by mutableStateOf(false)
        private set

    val showing
        get() = state.sheet?.card == Card.CopyLocal

    private var generation = 0L
    private var selecting: String? = null

    fun clear() {
        generation++
        selecting?.let { state.core.cancelLocalTabs(it) }
        selecting = null
        choices?.let { state.core.cancelLocalTabs(it.ticket) }
        review?.let { state.core.cancelLocalTabs(it.ticket) }
        choices = null
        review = null
        saving = false
    }

    fun start() {
        if (
            state.reviewing || state.side.locked || state.separate || !state.core.canCopyLocalTabs()
        )
            return
        state.dismiss()
        state.show(Card.CopyLocal)
        read(null, null)
    }

    fun back() {
        if (!showing || saving) return
        if (review == null) state.dismiss()
        else {
            clear()
            read(null, null)
        }
    }

    fun choose(index: Int) {
        val current = choices ?: return
        if (!showing || state.side.locked || index !in current.groups.indices) return
        val group = current.groups[index]
        if (group.tabs == 0u && group.folders == 0u) return
        selecting = current.ticket
        choices = null
        read(current.ticket, index)
    }

    private fun read(ticket: String?, index: Int?) {
        val token = ++generation
        queue {
            var next: LocalIndex? = null
            var data: LocalReview? = null
            try {
                if (token != generation || !showing) return@queue
                withContext(io) {
                    if (ticket == null) next = state.core.reviewLocalTabs()
                    else data = state.core.selectLocalTabs(ticket, checkNotNull(index).toUInt())
                }
                if (token == generation && showing && !state.side.locked) {
                    selecting = null
                    choices = next
                    review = data
                    next = null
                    data = null
                }
            } finally {
                // A late result must not replace a new review or dismiss a different sheet.
                if (token == generation && showing && choices == null && review == null)
                    state.dismiss()
                ticket?.let { state.core.cancelLocalTabs(it) }
                next?.let { state.core.cancelLocalTabs(it.ticket) }
                data?.let { state.core.cancelLocalTabs(it.ticket) }
            }
        }
    }

    fun confirm() {
        val selected = review ?: return
        if (!showing || saving || state.side.locked) return
        val token = generation
        saving = true
        queue {
            try {
                if (token != generation || !showing) return@queue
                val id = withContext(io) { state.core.confirmLocalTabs(selected.ticket) }
                if (token == generation && showing && !state.side.locked) {
                    if (id.isNotEmpty()) state.changeSpace(id)
                    state.revealing = !state.docked
                    state.message = "Copied to sync. Select a tab to load it."
                }
            } finally {
                if (token == generation) {
                    saving = false
                    if (showing) state.dismiss()
                }
            }
        }
    }
}
