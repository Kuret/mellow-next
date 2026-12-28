package app.mellownext.lab

import android.graphics.BitmapFactory
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicSecureTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.*
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import app.mellownext.core.DeviceLink
import app.mellownext.core.LinkCommand
import app.mellownext.core.LinkStep
import app.mellownext.core.Session

@Composable
internal fun DeviceLinkDialog(
    core: Session,
    page: DeviceLink,
    busy: Boolean,
    failure: String?,
    close: () -> Unit,
    send: (LinkCommand, String) -> Unit,
) {
    val p = LocalShades.current
    val context = LocalContext.current
    val step = page.step
    val input = remember(page.id, step) { TextFieldState() }
    DisposableEffect(input) { onDispose { input.clearText() } }
    var notice by remember(page.id, step) { mutableStateOf<String?>(null) }
    var scanning by remember(page.id, step) { mutableStateOf(false) }
    val command =
        when (step) {
            LinkStep.ENTER,
            LinkStep.SERVER_ENTRY -> LinkCommand.REVIEW
            LinkStep.SERVER_REVIEW -> LinkCommand.CONFIRM_SERVER
            LinkStep.LINKED -> LinkCommand.INVITE
            LinkStep.APPROVE -> LinkCommand.APPROVE
            else -> LinkCommand.NEXT
        }
    val scanningAllowed = step == LinkStep.ENTER || step == LinkStep.SERVER_ENTRY
    val editable = scanningAllowed || step == LinkStep.APPROVE
    fun submit() {
        if (busy) return
        notice = null
        val body = input.text.toString().trim()
        input.clearText()
        send(command, body)
    }
    PrivateDialog(
        onDismissRequest = close,
        properties =
            DialogProperties(
                securePolicy = SecureFlagPolicy.SecureOn,
                usePlatformDefaultWidth = false,
            ),
    ) {
        Surface(
            Modifier.safeDrawingPadding()
                .imePadding()
                .padding(15.dp)
                .widthIn(max = 428.dp)
                .fillMaxWidth()
                .semantics { paneTitle = page.title },
            color = p.panel,
            shape = RoundedCornerShape(24.dp),
            shadowElevation = 17.dp,
        ) {
            Column(
                Modifier.verticalScroll(rememberScrollState())
                    .padding(start = 21.dp, end = 21.dp, bottom = 18.dp, top = 14.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Glyph(R.drawable.ic_link, size = 20.dp, color = p.accent)
                    Text(
                        page.title,
                        Modifier.weight(1f),
                        fontSize = 20.sp,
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
                if (page.endpoint.isNotEmpty()) {
                    Row(
                        Modifier.fillMaxWidth()
                            .background(p.field, RoundedCornerShape(12.dp))
                            .padding(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(9.dp),
                    ) {
                        Glyph(R.drawable.ic_cloud, size = 18.dp, color = p.sub)
                        Text(page.endpoint, fontSize = 13.sp, lineHeight = 18.sp, color = p.ink)
                    }
                }
                Text(page.detail, color = p.sub, fontSize = 15.sp, lineHeight = 21.sp)
                if (scanning) {
                    LinkScanner(
                        serverChange = step == LinkStep.SERVER_ENTRY,
                        onCode = { raw ->
                            scanning = false
                            input.clearText()
                            if (!busy) send(LinkCommand.REVIEW, raw)
                        },
                        onStop = { scanning = false },
                        unavailable = {
                            scanning = false
                            notice = "Camera unavailable. Paste the code instead."
                        },
                    )
                } else if (editable) {
                    LinkInput(input, step, busy, ::submit)
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        if (scanningAllowed)
                            ScanLinkButton(
                                enabled = !busy,
                                start = {
                                    notice = null
                                    scanning = true
                                },
                                denied = {
                                    notice = "Camera access is off. You can paste the code."
                                },
                            )
                        TextButton(
                            onClick = {
                                val text = runCatching {
                                    context
                                        .clipboard()
                                        .primaryClip
                                        ?.getItemAt(0)
                                        ?.text
                                        ?.toString()
                                        ?.trim()
                                }
                                    .getOrNull()
                                if (text.isNullOrEmpty() || text.length > 768)
                                    notice = "Copy the code first."
                                else {
                                    input.setTextAndPlaceCursorAtEnd(text)
                                    notice = null
                                }
                            },
                            enabled = !busy,
                        ) {
                            Text("Paste code")
                        }
                    }
                }
                if (step == LinkStep.SHARE || step == LinkStep.BACKUP_CODE) {
                    val recovery = step == LinkStep.BACKUP_CODE
                    InviteImage(core, page.id, recovery)
                    TextButton(
                        modifier = Modifier.align(Alignment.CenterHorizontally),
                        enabled = !busy,
                        onClick = {
                            notice =
                                runCatching {
                                        context.copySensitive(core.deviceLinkText(page.id))
                                        "Code copied."
                                    }
                                    .getOrDefault("Couldn’t copy the code.")
                        },
                    ) {
                        Text(if (recovery) "Copy recovery code" else "Copy link code")
                    }
                }
                if (step == LinkStep.VERIFY) {
                    val digits =
                        remember(page.id) {
                            runCatching {
                                    core.deviceLinkText(page.id).chunked(4).joinToString(" ")
                                }
                                .getOrDefault("")
                        }
                    Text(
                        digits,
                        Modifier.align(Alignment.CenterHorizontally).padding(vertical = 10.dp),
                        fontFamily = FontFamily.Monospace,
                        letterSpacing = 3.sp,
                        fontWeight = FontWeight.Medium,
                        fontSize = 29.sp,
                        color = p.accent,
                    )
                }
                notice?.let { Text(it, color = p.sub, fontSize = 14.sp) }
                failure?.let {
                    Text(
                        it,
                        color = p.error,
                        fontSize = 14.sp,
                        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    )
                }
                if (!scanning)
                    Button(
                        onClick = ::submit,
                        enabled = !busy && (!editable || input.text.isNotBlank()),
                        modifier = Modifier.fillMaxWidth().heightIn(min = 47.dp),
                        shape = RoundedCornerShape(13.dp),
                    ) {
                        if (busy)
                            CircularProgressIndicator(
                                modifier = Modifier.size(20.dp),
                                strokeWidth = 2.dp,
                            )
                        else Text(page.primary, fontSize = 15.sp)
                    }
                if (!scanning && page.canChangeServer) {
                    TextButton(
                        modifier = Modifier.fillMaxWidth(),
                        enabled = !busy,
                        onClick = { send(LinkCommand.CHANGE_SERVER, "") },
                    ) {
                        Text("Update server key")
                    }
                }
                if (
                    page.id.isNotEmpty() && step != LinkStep.INSTALL && step != LinkStep.BACKUP_CODE
                ) {
                    TextButton(
                        modifier = Modifier.fillMaxWidth(),
                        onClick = { send(LinkCommand.CANCEL, "") },
                        enabled = !busy,
                    ) {
                        Text(
                            if (
                                step == LinkStep.REVIEW ||
                                    step == LinkStep.FIRST ||
                                    step == LinkStep.RESTORE
                            )
                                "Use a different code"
                            else if (
                                step == LinkStep.BEFORE_BACKUP ||
                                    step == LinkStep.SERVER_ENTRY ||
                                    step == LinkStep.SERVER_REVIEW
                            )
                                "Cancel"
                            else "Cancel link",
                            color = p.sub,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun ColumnScope.InviteImage(core: Session, id: String, recovery: Boolean) {
    val bitmap =
        remember(id) {
            runCatching {
                val encoded = core.deviceLinkQr(id)
                try {
                    BitmapFactory.decodeByteArray(encoded, 0, encoded.size)
                } finally {
                    encoded.fill(0)
                }
            }
                .getOrNull()
        }
    if (bitmap != null) {
        DisposableEffect(bitmap) { onDispose { bitmap.recycle() } }
        Image(
            bitmap.asImageBitmap(),
            contentDescription = if (recovery) "Private recovery code" else "Private link code",
            modifier = Modifier.align(Alignment.CenterHorizontally).size(212.dp),
            filterQuality = FilterQuality.None,
        )
    }
}

@Composable
private fun LinkInput(input: TextFieldState, step: LinkStep, busy: Boolean, submit: () -> Unit) {
    val p = LocalShades.current
    val digits = step == LinkStep.APPROVE
    val label =
        when (step) {
            LinkStep.APPROVE -> "Verification digits"
            LinkStep.SERVER_ENTRY -> "Server key change code"
            else -> "Setup, link or recovery code"
        }
    BasicSecureTextField(
        state = input,
        enabled = !busy,
        textObfuscationMode = TextObfuscationMode.Hidden,
        inputTransformation = InputTransformation.maxLengthReject(if (digits) 10 else 768),
        modifier =
            Modifier.fillMaxWidth()
                .semantics { contentDescription = label }
                .border(1.dp, p.accent, RoundedCornerShape(12.dp))
                .padding(horizontal = 13.dp),
        textStyle = TextStyle(color = p.ink, fontSize = 17.sp),
        cursorBrush = SolidColor(p.accent),
        keyboardOptions =
            KeyboardOptions(
                autoCorrectEnabled = false,
                keyboardType = if (digits) KeyboardType.NumberPassword else KeyboardType.Password,
                imeAction = ImeAction.Done,
            ),
        onKeyboardAction = { submit() },
        decorator = { field ->
            Box(Modifier.heightIn(min = 51.dp), contentAlignment = Alignment.CenterStart) {
                if (input.text.isEmpty()) Text(label, color = p.quiet, fontSize = 16.sp)
                field()
            }
        },
    )
}
