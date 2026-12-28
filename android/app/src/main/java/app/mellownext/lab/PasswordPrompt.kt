package app.mellownext.lab

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicSecureTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.mellownext.core.ProtectedEntry

@Composable
internal fun PasswordPrompt(
    entry: ProtectedEntry?,
    busy: Boolean,
    failure: String?,
    canKeepSites: Boolean,
    accept: (String, Boolean) -> Unit,
    cancel: () -> Unit,
) {
    // No rememberSaveable. Do not write either field to saved instance state.
    val input = remember { TextFieldState() }
    var first by remember { mutableStateOf<CharArray?>(null) }
    var issue by remember { mutableStateOf<String?>(null) }
    var rememberSites by remember { mutableStateOf(false) }
    val confirm = first != null
    val p = LocalShades.current
    val label =
        when {
            entry != null -> "Password"
            confirm -> "Repeat password"
            else -> "New password"
        }
    val requester = remember { FocusRequester() }
    LaunchedEffect(busy, confirm) {
        if (!busy) requester.requestFocus()
    }
    DisposableEffect(input) {
        onDispose {
            first?.fill('\u0000')
            input.clearText()
        }
    }
    fun submit() {
        if (busy) return
        val password = input.text.toString()
        input.clearText()
        issue = null
        val copy = first
        if (entry != null) {
            accept(password, false)
        } else if (copy == null) {
            rememberSites = false
            if (password.isBlank() || password.codePointCount(0, password.length) < 15)
                issue = "Choose a password of 15 to 256 characters."
            else first = password.toCharArray()
        } else {
            val matches = password.contentEquals(java.nio.CharBuffer.wrap(copy))
            copy.fill('\u0000')
            first = null
            if (matches) accept(password, rememberSites && canKeepSites)
            else {
                rememberSites = false
                issue = "The passwords don’t match. Enter a new password."
            }
        }
    }

    Box(
        Modifier.fillMaxSize().background(p.wash).safeDrawingPadding().imePadding(),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            Modifier.padding(16.dp).widthIn(max = 410.dp).fillMaxWidth(),
            color = p.panel,
            shape = RoundedCornerShape(22.dp),
            shadowElevation = 12.dp,
        ) {
            Column(
                Modifier.verticalScroll(rememberScrollState()).padding(22.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(9.dp),
                ) {
                    Glyph(R.drawable.ic_lock, size = 21.dp, color = p.accent)
                    Text(
                        when {
                            entry != null -> "Unlock " + entry.label
                            confirm -> "Confirm password"
                            else -> "Set password"
                        },
                        color = p.ink,
                        fontSize = 20.sp,
                        fontWeight = FontWeight.SemiBold,
                    )
                }
                Text(
                    when {
                        entry != null ->
                            "Enter this Space’s password. Tabs in this Space share site data within each engine."
                        confirm ->
                            "Enter the same password again. You’ll need it on each device. If you forget it, the Space can’t be unlocked."
                        else ->
                            "Use a unique test password of 15 to 256 characters. There’s no password reset. The password protects this Space’s records in Mellow Next. Your device protects saved site data."
                    },
                    color = p.sub,
                    fontSize = 14.sp,
                    lineHeight = 20.sp,
                )
                BasicSecureTextField(
                    state = input,
                    enabled = !busy,
                    textObfuscationMode = TextObfuscationMode.Hidden,
                    inputTransformation = InputTransformation.maxLengthReject(4096),
                    modifier =
                        Modifier.fillMaxWidth()
                            .focusRequester(requester)
                            .semantics { contentDescription = label }
                            .border(1.dp, p.accent, RoundedCornerShape(12.dp))
                            .padding(horizontal = 13.dp),
                    textStyle = TextStyle(color = p.ink, fontSize = 17.sp),
                    cursorBrush = SolidColor(p.accent),
                    keyboardOptions =
                        KeyboardOptions(
                            autoCorrectEnabled = false,
                            keyboardType = KeyboardType.Password,
                            imeAction = ImeAction.Done,
                        ),
                    onKeyboardAction = { submit() },
                    decorator = { field ->
                        Box(
                            Modifier.heightIn(min = 51.dp),
                            contentAlignment = Alignment.CenterStart,
                        ) {
                            if (input.text.isEmpty()) Text(label, color = p.quiet, fontSize = 16.sp)
                            field()
                        }
                    },
                )
                if (confirm && entry == null && canKeepSites) {
                    Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
                        Row(
                            Modifier.fillMaxWidth()
                                .heightIn(min = 48.dp)
                                .toggleable(rememberSites, enabled = !busy, role = Role.Checkbox) {
                                    rememberSites = it
                                }
                                .padding(vertical = 5.dp),
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Checkbox(
                                rememberSites,
                                onCheckedChange = null,
                                enabled = !busy,
                                colors =
                                    CheckboxDefaults.colors(
                                        checkedColor = p.accent,
                                        uncheckedColor = p.sub,
                                        checkmarkColor = p.panel,
                                    ),
                            )
                            Text(
                                "Keep Chromium site data after locking",
                                color = p.ink,
                                fontSize = 15.sp,
                            )
                        }
                        Text(
                            "Android protects saved cookies and storage on this device. The Space password doesn’t encrypt them. GeckoView site data stays temporary.",
                            color = p.sub,
                            fontSize = 13.sp,
                            lineHeight = 19.sp,
                        )
                    }
                }
                (issue ?: failure)?.let { Text(it, color = p.error, fontSize = 14.sp) }
                Text(
                    "If no tab from this Space is visible for five minutes, it locks. Leaving Mellow Next can lock it sooner. Locking discards unsaved edits.",
                    color = p.sub,
                    fontSize = 13.sp,
                    lineHeight = 19.sp,
                )
                Row(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    TextButton(onClick = cancel) { Text("Cancel", color = p.sub) }
                    Button(
                        onClick = ::submit,
                        enabled = !busy,
                        colors =
                            ButtonDefaults.buttonColors(
                                containerColor = p.accent,
                                contentColor = p.panel,
                            ),
                    ) {
                        Text(
                            when {
                                busy -> "Working…"
                                entry != null -> "Unlock"
                                confirm -> "Create Space"
                                else -> "Continue"
                            }
                        )
                    }
                }
            }
        }
    }
}
