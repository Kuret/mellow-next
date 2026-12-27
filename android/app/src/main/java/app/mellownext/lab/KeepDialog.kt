package app.mellownext.lab

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.mellownext.core.Address

/**
 * Only a local tap in Preview can offer a link. Never accept destination extras from other apps.
 */
internal class OfferedLink {
    var link by mutableStateOf<Address?>(null)
        private set

    fun offer(destination: Address) {
        link = destination
    }

    fun clear() {
        link = null
    }
}

@Composable
internal fun KeepDialog(state: BrowserState, link: Address, dismiss: () -> Unit) {
    val p = LocalShades.current
    var which by remember(link) { mutableStateOf("") }
    val space = state.side.spaces.find { it.id == which }
    val chosen = remember(space, state.side) { space?.let { state.core.workspace(it.id) } }
    fun keep(folder: String) {
        if (space != null) {
            dismiss()
            state.keep(link.url, space.id, folder)
        }
    }
    AlertDialog(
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
                Text(link.url, color = p.sub, maxLines = 3, overflow = TextOverflow.Ellipsis)
                Spacer(Modifier.height(6.dp))
                Text(
                    if (state.side.paired)
                        "This opens a synced tab. Preview sign-ins stay separate."
                    else "This opens the address in a new tab. Preview sign-ins stay separate.",
                    color = p.quiet,
                    fontSize = 13.sp,
                )
                Spacer(Modifier.height(10.dp))
                LazyColumn(Modifier.fillMaxWidth().heightIn(max = 360.dp)) {
                    if (chosen == null) {
                        items(state.side.spaces, key = { it.id }) { item ->
                            Destination(item.name, R.drawable.ic_panels_top_left) {
                                which = item.id
                            }
                        }
                    } else {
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
            if (space != null) TextButton(onClick = { which = "" }) { Text("All Spaces") }
        },
        confirmButton = { TextButton(onClick = dismiss) { Text("Cancel") } },
    )
}

@Composable
private fun Destination(label: String, icon: Int, level: Int = 0, apply: () -> Unit) {
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = 48.dp)
            .clickable(role = Role.Button, onClick = apply)
            .padding(start = (level.coerceAtMost(5) * 12).dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Glyph(icon, size = 18.dp)
        Spacer(Modifier.width(10.dp))
        Text(label, color = LocalShades.current.ink, maxLines = 2, overflow = TextOverflow.Ellipsis)
    }
}
