package app.mellownext.lab

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import app.mellownext.core.SyncDevice

@Composable
internal fun LinkedDevicesDialog(
    devices: List<SyncDevice>,
    busy: Boolean,
    failure: String?,
    notice: String?,
    close: () -> Unit,
    update: (SyncDevice?) -> Unit,
) {
    val p = LocalShades.current
    var target by remember(devices) { mutableStateOf<SyncDevice?>(null) }
    val peer = target
    val title = if (peer == null) "Linked devices" else "Remove ${peer.title}?"
    Dialog(
        onDismissRequest = {
            if (!busy) {
                if (peer != null) target = null else close()
            }
        },
        properties =
            DialogProperties(
                securePolicy = SecureFlagPolicy.SecureOn,
                usePlatformDefaultWidth = false,
            ),
    ) {
        Surface(
            Modifier.safeDrawingPadding()
                .padding(15.dp)
                .widthIn(max = 428.dp)
                .fillMaxWidth()
                .semantics { paneTitle = title },
            shape = RoundedCornerShape(24.dp),
            color = p.panel,
            shadowElevation = 17.dp,
        ) {
            key(peer?.id) {
                Column(
                    Modifier.verticalScroll(rememberScrollState())
                        .padding(start = 19.dp, end = 19.dp, top = 13.dp, bottom = 15.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(9.dp),
                    ) {
                        Glyph(R.drawable.ic_cloud_sync, size = 20.dp, color = p.accent)
                        Text(
                            title,
                            Modifier.weight(1f),
                            fontSize = 19.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = p.ink,
                        )
                        IconButton(
                            enabled = !busy,
                            onClick = close,
                            modifier = Modifier.semantics { contentDescription = "Close" },
                        ) {
                            Glyph(R.drawable.ic_x, size = 18.dp, color = p.sub)
                        }
                    }
                    when {
                        busy ->
                            CircularProgressIndicator(
                                modifier =
                                    Modifier.align(Alignment.CenterHorizontally)
                                        .padding(10.dp)
                                        .size(28.dp)
                            )
                        peer != null -> {
                            Text(peer.confirmation, color = p.sub, fontSize = 15.sp)
                            TextButton(
                                onClick = { target = null },
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Text("Cancel", color = p.ink)
                            }
                            Button(
                                onClick = {
                                    target = null
                                    update(peer)
                                },
                                modifier = Modifier.fillMaxWidth().heightIn(min = 47.dp),
                                shape = RoundedCornerShape(13.dp),
                                colors =
                                    ButtonDefaults.buttonColors(
                                        containerColor = p.error,
                                        contentColor = p.panel,
                                    ),
                            ) {
                                Text(if (peer.recovery) "Remove recovery code" else "Remove device")
                            }
                        }
                        else -> {
                            notice?.let {
                                Text(
                                    it,
                                    color = p.ink,
                                    fontSize = 14.sp,
                                    modifier =
                                        Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                                )
                            }
                            failure?.let {
                                Text(
                                    it,
                                    color = p.error,
                                    modifier =
                                        Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                                )
                            }
                            for (device in devices) {
                                Row(
                                    Modifier.fillMaxWidth()
                                        .background(p.field, RoundedCornerShape(13.dp))
                                        .padding(
                                            start = 14.dp,
                                            end = 7.dp,
                                            top = 8.dp,
                                            bottom = 8.dp,
                                        ),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Column(
                                        Modifier.weight(1f).padding(vertical = 4.dp),
                                        verticalArrangement = Arrangement.spacedBy(3.dp),
                                    ) {
                                        Text(
                                            device.title,
                                            color = p.ink,
                                            fontWeight = FontWeight.Medium,
                                            fontSize = 15.sp,
                                        )
                                        Text(
                                            device.detail,
                                            color = if (device.current) p.accent else p.sub,
                                            fontSize = 13.sp,
                                        )
                                    }
                                    if (!device.current)
                                        TextButton(
                                            onClick = { target = device },
                                            modifier =
                                                Modifier.semantics {
                                                    contentDescription = "Remove ${device.title}"
                                                },
                                        ) {
                                            Text("Remove", color = p.error)
                                        }
                                }
                            }
                            TextButton(
                                onClick = { update(null) },
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Text("Refresh", color = p.accent)
                            }
                        }
                    }
                }
            }
        }
    }
}
