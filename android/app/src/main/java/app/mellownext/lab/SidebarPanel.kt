package app.mellownext.lab

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.mellownext.core.Action
import app.mellownext.core.Row as TabRow
import app.mellownext.core.Sidebar

@Composable
internal fun SidebarPanel(
    sidebar: Sidebar,
    selected: String,
    modifier: Modifier,
    select: (String) -> Unit,
    open: (String) -> Unit,
    toggle: () -> Unit,
    pair: () -> Unit,
    perform: (Action, String, String) -> Unit,
) {
    var menu by remember { mutableStateOf("") }
    var renaming by remember { mutableStateOf<TabRow?>(null) }
    Column(modifier.fillMaxHeight().padding(horizontal = 16.dp)) {
        Row(
            horizontalArrangement = Arrangement.spacedBy(10.dp),
            modifier = Modifier.padding(vertical = 14.dp),
        ) {
            Button(onClick = { perform(Action.NEW_TAB, "", "") }, modifier = Modifier.weight(1f)) {
                Text("＋  New tab")
            }
            OutlinedButton(onClick = { perform(Action.NEW_FOLDER, "", "") }) { Text("Folder") }
        }
        LazyColumn(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            if (sidebar.rows.isEmpty()) {
                item {
                    Text("Test Space", fontSize = 25.sp, fontWeight = FontWeight.SemiBold)
                    Text(
                        "Open a tab to start. Its short edit ID appears in the green strip on every connected device.",
                        color = Quiet,
                        modifier = Modifier.padding(top = 8.dp),
                    )
                }
            }
            items(sidebar.rows, key = { it.id }) { row ->
                val active = row.id == selected
                Row(
                    Modifier.fillMaxWidth()
                        .background(if (active) Mint else Paper, RoundedCornerShape(14.dp))
                        .clickable { select(row.id) }
                        .padding(start = (10 + 13 * row.depth.toInt().coerceAtMost(5)).dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        if (row.folder) "▾" else if (row.split) "◫" else "○",
                        color = Pine,
                        fontSize = 19.sp,
                    )
                    Column(Modifier.weight(1f).padding(horizontal = 10.dp, vertical = 7.dp)) {
                        Text(
                            row.title,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            fontWeight =
                                if (active || row.folder) FontWeight.Bold else FontWeight.Medium,
                        )
                        val hint =
                            listOfNotNull(
                                if (row.recovered) "Recovered" else null,
                                if (row.split) "Split" else null,
                                if (!row.folder && row.requested != "Inherit") row.requested
                                else null,
                            )
                        if (hint.isNotEmpty())
                            Text(hint.joinToString(" · "), fontSize = 12.sp, color = Quiet)
                    }
                    Box {
                        TextButton(
                            onClick = {
                                menu = row.id
                                select(row.id)
                            },
                            contentPadding = PaddingValues(0.dp),
                            modifier = Modifier.size(48.dp),
                        ) {
                            Text("•••")
                        }
                        DropdownMenu(expanded = menu == row.id, onDismissRequest = { menu = "" }) {
                            fun edit(action: Action) {
                                menu = ""
                                perform(action, row.id, "")
                            }
                            DropdownMenuItem(
                                text = { Text("Rename") },
                                onClick = {
                                    menu = ""
                                    renaming = row
                                },
                            )
                            DropdownMenuItem(
                                text = { Text("Move up") },
                                onClick = { edit(Action.MOVE_UP) },
                            )
                            DropdownMenuItem(
                                text = { Text("Move down") },
                                onClick = { edit(Action.MOVE_DOWN) },
                            )
                            DropdownMenuItem(
                                text = { Text("Move into folder above") },
                                onClick = { edit(Action.NEST) },
                            )
                            DropdownMenuItem(
                                text = { Text("Move out of folder") },
                                onClick = { edit(Action.OUTDENT) },
                            )
                            if (!row.folder) {
                                DropdownMenuItem(
                                    text = {
                                        Text(if (row.split) "Load split" else "Load test page")
                                    },
                                    onClick = {
                                        menu = ""
                                        open(row.id)
                                    },
                                )
                                if (row.split)
                                    DropdownMenuItem(
                                        text = { Text("Swap panes") },
                                        onClick = { edit(Action.SWAP) },
                                    )
                                DropdownMenuItem(
                                    text = { Text("Engine · ${row.tabEngine}") },
                                    onClick = { edit(Action.TAB_ENGINE) },
                                )
                                DropdownMenuItem(
                                    text = {
                                        Text(
                                            if (row.split) "Remove split"
                                            else "Split with another tab"
                                        )
                                    },
                                    onClick = { edit(Action.SPLIT) },
                                )
                                DropdownMenuItem(
                                    text = { Text("Test navigation") },
                                    onClick = { edit(Action.NAVIGATE) },
                                )
                            }
                            DropdownMenuItem(
                                text = { Text(if (row.folder) "Remove folder" else "Close tab") },
                                onClick = { edit(Action.CLOSE) },
                            )
                        }
                    }
                }
            }
        }
        HorizontalDivider()
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            TextButton(
                onClick = { perform(Action.GLOBAL_ENGINE, "", "") },
                modifier = Modifier.weight(1f),
            ) {
                Text(
                    "Global · ${if (sidebar.globalEngine == "Inherit") "Platform default" else sidebar.globalEngine}"
                )
            }
            TextButton(
                onClick = { perform(Action.SPACE_ENGINE, "", "") },
                modifier = Modifier.weight(1f),
            ) {
                Text("Space · ${sidebar.spaceEngine}")
            }
        }
        if (sidebar.paired)
            TextButton(onClick = toggle, modifier = Modifier.fillMaxWidth()) {
                Text(if (sidebar.status == "Offline") "Reconnect" else "Go offline")
            }
        else
            TextButton(onClick = pair, modifier = Modifier.fillMaxWidth()) {
                Text("Import test profile")
            }
    }

    renaming?.let { row ->
        var name by remember(row.id) { mutableStateOf(row.title) }
        AlertDialog(
            onDismissRequest = { renaming = null },
            title = { Text("Rename") },
            text = {
                OutlinedTextField(value = name, onValueChange = { name = it }, singleLine = true)
            },
            confirmButton = {
                TextButton(
                    enabled = name.isNotBlank(),
                    onClick = {
                        renaming = null
                        perform(Action.RENAME, row.id, name)
                    },
                ) {
                    Text("Save")
                }
            },
            dismissButton = { TextButton(onClick = { renaming = null }) { Text("Cancel") } },
        )
    }
}
