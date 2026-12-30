package app.mellownext.lab

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import app.mellownext.core.Address
import app.mellownext.core.Session
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

/**
 * Only a local tap in Preview can offer a link. Never accept destination extras from other apps.
 */
internal class OfferedLink {
    class Offer(val address: Address) {
        private var session: Session? = null

        fun claim(owner: Session): Boolean {
            if (session == null) session = owner
            return session === owner
        }
    }

    var pending by mutableStateOf<Offer?>(null)
        private set

    val link
        get() = pending?.address

    fun offer(destination: Address) {
        pending = Offer(destination)
    }

    fun clear() {
        pending = null
    }
}

@Composable
internal fun OfferedLink.ForSession(
    session: Session,
    content: @Composable (OfferedLink.Offer) -> Unit,
) {
    val offer = pending ?: return
    var accepted by remember(offer, session) { mutableStateOf(false) }
    LaunchedEffect(offer, session) {
        if (pending === offer) {
            if (offer.claim(session)) accepted = true else clear()
        }
    }
    if (accepted && pending === offer) content(offer)
}

// Child Spaces have their own Home IDs. A folder choice belongs to the exact
// BrowserState that supplied it, including when a parked Space is reused.
private class DestinationSpace(val browser: BrowserState, val id: String, val name: String)

@Composable
internal fun KeepDialog(
    state: BrowserState,
    link: Address,
    dismiss: () -> Unit,
    window: BrowserPartitions? = null,
    protectedLabel: String? = null,
    protect: ((String) -> Unit)? = null,
    current: () -> Boolean = { true },
) {
    // On a multi-window device Preview can hand off a link without
    // pausing the browser Activity first.
    DisposableEffect(state) {
        state.choosingLink = true
        onDispose { state.choosingLink = false }
    }
    val p = LocalShades.current
    val scope = rememberCoroutineScope()
    val main = window?.root ?: state
    val fixed = state.protectedSpace || (state.separate && window == null)
    var selected by
        remember(state, link) {
            mutableStateOf(
                if (fixed)
                    DestinationSpace(
                        state,
                        state.side.spaceId,
                        protectedLabel ?: state.side.spaceName,
                    )
                else null
            )
        }
    var busy by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf(false) }
    val space = selected
    val review = space?.browser
    val chosen =
        remember(space, review?.side) {
            if (space != null && !space.browser.side.locked)
                space.browser.core.workspace(space.id).takeIf {
                    !it.locked && it.spaceId == space.id
                }
            else null
        }

    fun keep(folder: String) {
        if (space == null || chosen == null || selected !== space || busy || !current()) return
        if (window != null && !window.chooseForLink(state, space.browser)) {
            failed = true
            return
        }
        if (state.protectedSpace && !state.core.protectedActive()) return
        dismiss()
        space.browser.keep(link.url, space.id, folder)
    }

    fun openIsolated(id: String, name: String) {
        if (window == null || busy || !current()) return
        busy = true
        failed = false
        scope.launch {
            try {
                val child = window.reviewIsolated(id)
                if (current() && window.current === state) {
                    if (child != null) selected = DestinationSpace(child, child.side.spaceId, name)
                    else failed = true
                }
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                failed = true
            } finally {
                busy = false
            }
        }
    }

    val isolated = if (window != null && space == null) main.core.isolatedSpaces() else emptyList()
    val locked = if (protect != null && space == null) main.core.protectedSpaces() else emptyList()

    AlertDialog(
        properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
        onDismissRequest = dismiss,
        containerColor = p.panel,
        title = {
            Text(
                space?.name ?: "Keep in a Space",
                color = p.ink,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        },
        text = {
            Column {
                Text(
                    link.url,
                    Modifier.fillMaxWidth()
                        .heightIn(max = 92.dp)
                        .verticalScroll(rememberScrollState()),
                    color = p.sub,
                )
                Spacer(Modifier.height(6.dp))
                Text(
                    if (failed || (space != null && chosen == null)) "Couldn’t open this Space."
                    else if (state.side.paired)
                        "This opens a synced tab. Preview sign-ins stay separate."
                    else "This opens the address in a new tab. Preview sign-ins stay separate.",
                    color = p.quiet,
                    fontSize = 13.sp,
                )
                Spacer(Modifier.height(10.dp))
                LazyColumn(Modifier.fillMaxWidth().heightIn(max = 360.dp)) {
                    if (busy) {
                        item { LinearProgressIndicator(Modifier.fillMaxWidth()) }
                    } else if (space == null) {
                        items(main.side.spaces, key = { it.id }) { item ->
                            Destination(item.name, R.drawable.ic_panels_top_left) {
                                failed = false
                                selected = DestinationSpace(main, item.id, item.name)
                            }
                        }
                        items(isolated, key = { "isolated-" + it.id }) { item ->
                            Destination(item.label, R.drawable.ic_box, hint = "Isolated") {
                                openIsolated(item.id, item.label)
                            }
                        }
                        items(locked, key = { "protected-" + it.id }) { item ->
                            Destination(item.label, R.drawable.ic_lock, hint = "Unlock") {
                                if (current() && !busy) protect?.invoke(item.id)
                            }
                        }
                    } else if (chosen != null) {
                        item {
                            Destination("Keep in this Space", R.drawable.ic_arrow_up_right) {
                                keep("")
                            }
                        }
                        items(chosen.rows.filter { it.folder }, key = { it.id }) { item ->
                            Destination(item.title, R.drawable.ic_folder, item.depth.toInt()) {
                                keep(item.id)
                            }
                        }
                    }
                }
            }
        },
        dismissButton = {
            if (space != null && !fixed)
                TextButton(
                    onClick = {
                        failed = false
                        selected = null
                    }
                ) {
                    Text("All Spaces")
                }
        },
        confirmButton = { TextButton(onClick = dismiss) { Text("Cancel") } },
    )
}

@Composable
private fun Destination(
    label: String,
    icon: Int,
    level: Int = 0,
    hint: String? = null,
    apply: () -> Unit,
) {
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = 48.dp)
            .clickable(role = Role.Button, onClick = apply)
            .padding(start = (level.coerceAtMost(5) * 12).dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Glyph(icon, size = 18.dp)
        Spacer(Modifier.width(10.dp))
        Text(
            label,
            Modifier.weight(1f),
            color = LocalShades.current.ink,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
        if (hint != null)
            Text(
                hint,
                Modifier.padding(start = 8.dp),
                color = LocalShades.current.sub,
                fontSize = 12.sp,
            )
    }
}
