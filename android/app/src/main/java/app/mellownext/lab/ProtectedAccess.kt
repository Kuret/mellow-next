package app.mellownext.lab

import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.compose.runtime.*
import androidx.lifecycle.lifecycleScope
import app.mellownext.core.*
import kotlinx.coroutines.*

// Only called after creating a fresh password-protected Space. A failure
// to enable a named store must never retry creation or use a shared store.
internal fun newProtectedState(child: Session, profiles: Boolean, remember: Boolean): BrowserState {
    val requested = remember && profiles && child.isProtected()
    if (requested) {
        try {
            child.changeAndroidSites(null, true, true)
        } catch (_: LabException) {
            // Read back the committed policy below, including on an error.
        }
    }
    return BrowserState(child, profiles = profiles).also {
        if (requested && !it.canUseChromium)
            it.message = "Space created. Couldn’t save site data. Check Settings."
    }
}

/**
 * A password, an incoming URL or an import never goes into an intent, a ViewModel or saved state.
 * Losing the foreground revokes the ticket as well as any grant that finished derivation in the
 * meantime.
 */
internal class ProtectedAccess(private val activity: BrowserActivity) {
    private class Prompt(
        val window: BrowserPartitions,
        val source: BrowserState,
        val entry: ProtectedEntry?,
        val title: String,
        val snapshots: List<Uri>,
        val link: Address?,
    ) {
        var ticket by mutableStateOf<String?>(null)
        var failure by mutableStateOf<String?>(null)
    }

    private class Destination(val state: BrowserState, val label: String, val address: Address)

    private var incoming by mutableStateOf<Destination?>(null)
    private var prompt by mutableStateOf<Prompt?>(null)
    val asking
        get() = prompt != null

    val reviewing
        get() = incoming != null

    fun request(
        id: String?,
        title: String? = null,
        snapshots: List<Uri> = emptyList(),
        link: Address? = null,
    ): Boolean {
        val window = activity.owner.partitions ?: return false
        val source = window.current
        val root = window.root.core
        if (
            !activity.awake ||
                !source.foreground ||
                activity.owner.busy ||
                asking ||
                reviewing ||
                root.sidebar().locked
        )
            return false
        val selectedSnapshots = snapshots.toList()
        if (
            listOfNotNull(title, selectedSnapshots.takeIf { it.isNotEmpty() }, link).size > 1 ||
                (id != null && title != null)
        )
            return false
        if (selectedSnapshots.isNotEmpty() && validateZenUris(selectedSnapshots) != null)
            return false
        if (link != null && (id == null || webAddress(link.url) != link)) return false
        val entry =
            if (id == null) null
            else root.protectedSpaces().firstOrNull { it.id == id } ?: return false
        val offer = Prompt(window, source, entry, title.orEmpty(), selectedSnapshots, link)
        activity.secureDisplay()
        source.dismiss()
        id?.let { window.protectedState(it, reviewingLink = link != null) }
            ?.let {
                return enter(offer, it)
            }
        prompt = offer
        return true
    }

    private fun enter(offer: Prompt, state: BrowserState): Boolean {
        if (
            !activity.awake ||
                activity.owner.partitions !== offer.window ||
                (offer.entry != null && state.sitePartition?.id != offer.entry.id) ||
                !offer.window.enterProtected(offer.source, state)
        )
            return false
        prompt = null
        offer.link?.let { incoming = Destination(state, requireNotNull(offer.entry).label, it) }
        if (offer.snapshots.isNotEmpty()) {
            activity.lifecycleScope.launch {
                state.imports.reviewDocuments(offer.snapshots, activity.contentResolver)
            }
        }
        return true
    }

    fun cancel() {
        incoming = null
        val offer = prompt ?: return
        prompt = null
        offer.ticket?.let { ticket ->
            runCatching { offer.window.root.core.cancelProtected(ticket) }
        }
    }

    private fun submit(offer: Prompt, password: String, remember: Boolean) {
        if (prompt !== offer || !activity.awake || offer.ticket != null) return
        val root = offer.window.root.core
        val profiles = offer.window.root.canUseChromium
        val ticket = runCatching { root.beginProtected() }.getOrNull() ?: return cancel()
        offer.ticket = ticket
        offer.failure = null
        activity.lifecycleScope.launch {
            var opened: Session? = null
            try {
                val state =
                    withContext(Dispatchers.IO) {
                        val child =
                            if (offer.entry == null)
                                root.createNamedProtected(ticket, offer.title, password)
                            else root.openProtected(ticket, offer.entry.id, password)
                        opened = child
                        if (offer.entry == null) newProtectedState(child, profiles, remember)
                        else BrowserState(child, profiles = profiles)
                    }
                if (prompt === offer && enter(offer, state)) opened = null
                else {
                    state.close()
                    if (prompt === offer) cancel()
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                if (prompt === offer)
                    offer.failure = (e as? LabException)?.message ?: "Couldn’t open this Space."
            } finally {
                opened?.let { unused ->
                    runCatching { unused.lock() }
                    unused.close()
                }
                offer.ticket = null
            }
        }
    }

    @Composable
    fun Challenge() {
        val offer = prompt ?: return
        key(offer) {
            BackHandler { cancel() }
            PasswordPrompt(
                offer.entry,
                offer.ticket != null,
                offer.failure,
                offer.window.root.canUseChromium,
                { password, keep -> submit(offer, password, keep) },
                ::cancel,
            )
        }
    }

    @Composable
    fun Link(state: BrowserState) {
        val offer = incoming ?: return
        if (state !== offer.state) {
            SideEffect { if (incoming === offer) incoming = null }
            return
        }
        KeepDialog(
            state,
            offer.address,
            dismiss = { if (incoming === offer) incoming = null },
            protectedLabel = offer.label,
            current = {
                activity.awake &&
                    incoming === offer &&
                    activity.owner.partitions?.current === state &&
                    state.core.protectedActive()
            },
        )
    }
}
