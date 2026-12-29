package app.mellownext.lab

import androidx.compose.runtime.*
import app.mellownext.core.*
import kotlinx.coroutines.*

/** Only a reviewed URL crosses the boundary. The original renderer always belongs to its Space. */
internal class MobileTransfers(
    private val state: BrowserState,
    private val io: CoroutineDispatcher,
    private val queue: (suspend () -> Unit) -> Unit,
) {
    var pending by mutableStateOf<List<AddressMove>>(emptyList())
        private set

    fun clear() {
        pending = emptyList()
    }

    fun refresh() {
        queue {
            val previous = pending
            reload()
            if (previous.isEmpty() && pending.isNotEmpty()) {
                state.message =
                    "An address move was interrupted. Open Unfinished moves to review it."
            }
        }
    }

    private suspend fun reload() {
        val moves = withContext(io) { state.core.pendingAddressMoves() }
        pending = if (state.side.locked) emptyList() else moves
    }

    private fun eligible(request: AddressMove): Boolean {
        if (
            !request.available ||
                !state.foreground ||
                state.side.locked ||
                state.replacement?.id == request.tab
        )
            return false
        val page = state.tabs[request.tab] ?: return true
        return page.canReplace && !page.recovered && page.url == request.url
    }

    fun review(tab: String, target: String) {
        val origin = state.sheet ?: return
        if (origin.card != Card.Move && origin.card != Card.Unfinished) return
        queue {
            if (state.sheet !== origin) return@queue
            val request = withContext(io) { state.core.reviewAddressMove(tab, target) }
            if (state.sheet !== origin || !state.foreground) return@queue
            if (eligible(request) || request.receipt != null) {
                state.sheet = Sheet(Card.ConfirmMove, tab, move = request)
            } else {
                state.dismiss()
                state.message = "Open this tab’s saved address before moving it."
            }
        }
    }

    fun confirm(request: AddressMove) {
        if (!state.foreground || state.side.locked || state.sheet?.move != request) return
        state.dismiss()
        queue {
            if (!eligible(request)) {
                state.message = "The page changed. Review the address again."
                return@queue
            }
            val original = state.tabs[request.tab]
            try {
                withContext(io) { state.core.confirmAddressMove(request) }
                // Follow normal remote-close handling so an edited form stays in Recovered.
                state.observe()
                if (!state.foreground || state.side.locked) return@queue
                state.message =
                    if (original?.recovered == true)
                        "Address moved. Your draft is in Recovered on this device."
                    else "Address moved to ${request.target.label}."
            } catch (e: LabException) {
                if (!state.foreground || state.side.locked) return@queue
                reload()
                if (pending.none { it.tab == request.tab }) throw e
                state.message =
                    "An address move was interrupted. Open Unfinished moves to review it."
            }
        }
    }

    fun stop(request: AddressMove) {
        val receipt = request.receipt ?: return
        if (!state.foreground || state.side.locked || state.sheet?.move != request) return
        state.dismiss()
        queue {
            withContext(io) { state.core.stopAddressMove(request.tab, receipt) }
            reload()
        }
    }
}
