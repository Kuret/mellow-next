package app.mellownext.lab

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import app.mellownext.core.LocalGroup
import app.mellownext.core.LocalItem

private fun LocalGroup.counts(): String = buildList {
    fun quantity(n: UInt, name: String) {
        if (n > 0u) add("$n $name" + if (n == 1u) "" else "s")
    }
    quantity(tabs, "tab")
    quantity(folders, "folder")
    quantity(splits, "split")
    if (skipped > 0u) add("$skipped skipped")
}
    .joinToString(" · ")

private fun LocalGroup.target(): String {
    if (essentials) return "Add to synced Essentials"
    val label = if (createSpace) "New Space" else "Add to Space"
    return "$label · $destination" + if (engine == "Inherit") "" else " · $engine"
}

@Composable
private fun CopyRow(row: LocalItem) {
    val p = LocalShades.current
    Row(
        Modifier.fillMaxWidth()
            .padding(
                start = (8 * row.depth.coerceAtMost(6u).toInt() + 8).dp,
                end = 8.dp,
                top = 10.dp,
                bottom = 10.dp,
            ),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Glyph(
            if (row.folder) R.drawable.ic_folder else R.drawable.ic_globe,
            size = 17.dp,
            color = p.sub,
        )
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(row.title, color = p.ink, fontWeight = FontWeight.Medium, fontSize = 15.sp)
            val note = buildList {
                if (row.parent.isNotEmpty()) add("In " + row.parent)
                if (row.engine.isNotEmpty() && row.engine != "Inherit") add(row.engine)
                if (row.split > 0u) add("Split " + row.split)
            }
                .joinToString(" · ")
            if (note.isNotEmpty()) Text(note, color = p.sub, fontSize = 13.sp, lineHeight = 18.sp)
            if (row.url.isNotEmpty())
                Text(row.url, color = p.sub, fontSize = 13.sp, lineHeight = 18.sp)
        }
    }
    HorizontalDivider(color = p.line)
}

@Composable
internal fun LocalCopyDialog(state: BrowserState) {
    val flow = state.localCopy
    val p = LocalShades.current
    val source = flow.choices
    val review = flow.review
    val choices =
        remember(source?.ticket) {
            source?.groups?.withIndex()?.filter { (_, g) -> g.tabs > 0u || g.folders > 0u }
        }
    val title =
        when {
            review != null -> "Review local tabs"
            choices?.isEmpty() == true -> "No new local tabs or folders"
            else -> "Copy local tabs"
        }
    PrivateDialog(
        onDismissRequest = flow::back,
        properties =
            DialogProperties(
                securePolicy = SecureFlagPolicy.SecureOn,
                usePlatformDefaultWidth = false,
            ),
    ) {
        Surface(
            Modifier.safeDrawingPadding()
                .padding(12.dp)
                .widthIn(max = 450.dp)
                .fillMaxWidth()
                .semantics { paneTitle = title },
            shape = RoundedCornerShape(22.dp),
            color = p.panel,
            shadowElevation = 17.dp,
        ) {
            Column(Modifier.padding(12.dp)) {
                Row(
                    Modifier.fillMaxWidth().padding(start = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Glyph(R.drawable.ic_layers, color = p.accent)
                    Text(
                        title,
                        Modifier.weight(1f).padding(horizontal = 10.dp).semantics { heading() },
                        fontWeight = FontWeight.SemiBold,
                        fontSize = 17.sp,
                        color = p.ink,
                    )
                    Tool(R.drawable.ic_x, "Dismiss", enabled = !flow.saving, size = 19.dp) {
                        state.dismiss()
                    }
                }
                when {
                    choices != null ->
                        LazyColumn(Modifier.weight(1f, fill = false)) {
                            if (choices.isEmpty()) {
                                item {
                                    InfoLine(
                                        R.drawable.ic_check,
                                        "You can copy ordinary Spaces and Essentials. Items you already copied stay as they are, even if you closed them in sync.",
                                    )
                                }
                            } else {
                                item {
                                    InfoLine(
                                        R.drawable.ic_cloud,
                                        "Choose a Space or Essentials to review. Originals stay on this device.",
                                    )
                                }
                                itemsIndexed(choices) { _, choice ->
                                    val group = choice.value
                                    ImportChoice(
                                        if (group.essentials) R.drawable.ic_star
                                        else R.drawable.ic_layers,
                                        group.name,
                                        group.counts(),
                                    ) {
                                        flow.choose(choice.index)
                                    }
                                }
                            }
                        }
                    review != null && !flow.saving -> {
                        LazyColumn(Modifier.weight(1f, fill = false)) {
                            item {
                                InfoLine(
                                    R.drawable.ic_layers,
                                    review.group.name + " · " + review.group.counts(),
                                )
                                InfoLine(R.drawable.ic_arrow_right, review.group.target())
                                InfoLine(
                                    R.drawable.ic_cloud,
                                    "Linked devices will receive the names and full addresses below. Check the links for private information. Sign-ins and history stay on this device.",
                                )
                                if (review.group.skipped > 0u)
                                    InfoLine(
                                        R.drawable.ic_check,
                                        "Previously copied items are skipped. New items are also skipped when their folder was closed or moved to another Space.",
                                    )
                            }
                            itemsIndexed(review.items) { _, row -> CopyRow(row) }
                        }
                        Row(
                            Modifier.fillMaxWidth().padding(top = 8.dp),
                            horizontalArrangement = Arrangement.spacedBy(9.dp, Alignment.End),
                        ) {
                            TextButton(onClick = flow::back) { Text("Back", color = p.ink) }
                            Button(
                                onClick = flow::confirm,
                                colors =
                                    ButtonDefaults.buttonColors(
                                        containerColor = p.accent,
                                        contentColor = p.panel,
                                    ),
                            ) {
                                Text("Copy to sync")
                            }
                        }
                    }
                    else ->
                        Box(
                            Modifier.fillMaxWidth().padding(22.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            CircularProgressIndicator(Modifier.size(27.dp), color = p.accent)
                        }
                }
            }
        }
    }
}
