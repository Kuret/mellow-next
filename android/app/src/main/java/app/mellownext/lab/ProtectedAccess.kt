package app.mellownext.lab

import android.content.ContentResolver
import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.compose.runtime.*
import androidx.lifecycle.lifecycleScope
import app.mellownext.core.*
import kotlinx.coroutines.*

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
        val snapshot: Uri?,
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
        snapshot: Uri? = null,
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
        if (listOfNotNull(title, snapshot, link).size > 1 || (id != null && title != null))
            return false
        if (snapshot != null && snapshot.scheme != ContentResolver.SCHEME_CONTENT) return false
        if (link != null && (id == null || webAddress(link.url) != link)) return false
        val entry =
            if (id == null) null
            else root.protectedSpaces().firstOrNull { it.id == id } ?: return false
        val offer = Prompt(window, source, entry, title.orEmpty(), snapshot, link)
        activity.secureDisplay()
        source.dismiss()
        id?.let { window.protectedState(it) }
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
        offer.snapshot?.let { uri ->
            activity.lifecycleScope.launch {
                state.imports.reviewDocument(uri, activity.contentResolver)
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

    private fun submit(offer: Prompt, password: String) {
        if (prompt !== offer || !activity.awake || offer.ticket != null) return
        val root = offer.window.root.core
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
                        BrowserState(child, profiles = offer.window.root.canUseChromium)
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
                { submit(offer, it) },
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
