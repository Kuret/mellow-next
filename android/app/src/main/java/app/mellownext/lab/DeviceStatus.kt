package app.mellownext.lab

import android.os.SystemClock
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import kotlinx.coroutines.delay

private val DeviceInput.title
    get() =
        when (this) {
            DeviceInput.Camera -> "Camera"
            DeviceInput.Microphone -> "Microphone"
            DeviceInput.Both -> "Camera and microphone"
        }

private val DeviceInput.icon
    get() = if (camera) R.drawable.ic_video else R.drawable.ic_mic

// Asking Android is a separate step from allowing the site. No engine
// callback can launch this dialog. Activity recreation drops the attempt.
@Composable
internal fun DeviceSetup(state: BrowserState, page: MobileTab) {
    val context = LocalContext.current
    val media = page.media ?: return
    if (media !== state.media) return
    var expanded by remember(page) { mutableStateOf<PageTicket?>(null) }
    var waiting by remember(page) { mutableStateOf<Pair<PageTicket, DeviceInput>?>(null) }
    var approved by remember(page) { mutableStateOf<Pair<PageTicket, DeviceInput>?>(null) }
    fun start(site: PageTicket, devices: DeviceInput) {
        if (state.current !== page || state.sheet?.card != Card.Shield) return
        if (media.listen(page, site, devices)) {
            state.dismiss()
            state.revealing = false
            state.message = "Use the site’s camera or microphone button within a minute."
        } else state.message = "The page or its permissions changed. Try again."
    }
    val launcher =
        rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
            val expected = waiting
            waiting = null
            if (expected != null) {
                if (
                    it.isNotEmpty() &&
                        it.values.all { granted -> granted } &&
                        expected.second.available(context)
                )
                    approved = expected
                else state.message = "Android didn’t allow access. The site stays blocked."
            }
        }
    LaunchedEffect(approved, state.foreground, page.visible) {
        if (state.foreground && page.visible)
            approved?.let { (site, choice) ->
                approved = null
                if (expanded === site) start(site, choice)
            }
    }
    if (media.grant != null || media.listening != null || media.request != null) return
    val site = page.access.current ?: return
    if (site.origin.length > 120 || !site.origin.startsWith("https://")) return
    if (expanded !== site) {
        Option(R.drawable.ic_video, "Camera and microphone…", "Off") { expanded = site }
        return
    }
    Note(
        "Choose which devices to review. You’ll approve or block the request before the site gets access."
    )
    for (devices in DeviceInput.entries) {
        Option(
            devices.icon,
            if (devices == DeviceInput.Both) "Review both"
            else "Review ${devices.title.lowercase()}",
        ) {
            if (
                waiting != null ||
                    approved != null ||
                    page.access.current !== site ||
                    state.current !== page ||
                    state.sheet?.card != Card.Shield
            )
                return@Option
            val missing =
                devices.permissions.filter {
                    context.checkSelfPermission(it) !=
                        android.content.pm.PackageManager.PERMISSION_GRANTED
                }
            if (missing.isEmpty()) start(site, devices)
            else {
                waiting = site to devices
                try {
                    launcher.launch(missing.toTypedArray())
                } catch (_: RuntimeException) {
                    waiting = null
                    state.message = "Couldn’t ask Android for permission."
                }
            }
        }
    }
    Option(R.drawable.ic_x, "Cancel") { expanded = null }
}

@Composable
private fun DeviceDialog(
    title: String,
    origin: String?,
    explanation: String,
    cancelLabel: String,
    confirmLabel: String,
    dismiss: () -> Unit,
    confirm: () -> Unit,
) {
    val p = LocalShades.current
    var ready by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        delay(400)
        ready = true
    }
    PrivateDialog(
        onDismissRequest = dismiss,
        properties =
            DialogProperties(
                securePolicy = SecureFlagPolicy.SecureOn,
                usePlatformDefaultWidth = false,
            ),
    ) {
        Surface(
            modifier =
                Modifier.padding(16.dp).widthIn(max = 428.dp).fillMaxWidth().semantics {
                    paneTitle = title
                },
            shape = RoundedCornerShape(22.dp),
            color = p.panel,
            shadowElevation = 17.dp,
        ) {
            Column(
                Modifier.padding(20.dp).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(
                    title,
                    fontSize = 19.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = p.ink,
                    modifier = Modifier.semantics { heading() },
                )
                if (origin != null)
                    Text(origin, fontSize = 15.sp, color = p.ink, fontWeight = FontWeight.Medium)
                Text(explanation, fontSize = 15.sp, color = p.sub, lineHeight = 21.sp)
                HorizontalDivider(color = p.line)
                OutlinedButton(onClick = dismiss, modifier = Modifier.fillMaxWidth()) {
                    Text(cancelLabel)
                }
                Button(onClick = confirm, enabled = ready, modifier = Modifier.fillMaxWidth()) {
                    Text(confirmLabel)
                }
            }
        }
    }
}

@Composable
private fun DeviceChip(
    devices: DeviceInput,
    label: String,
    modifier: Modifier,
    active: Boolean,
    click: () -> Unit,
) {
    Surface(
        modifier = modifier.padding(6.dp).widthIn(max = 320.dp),
        onClick = click,
        shape = RoundedCornerShape(22.dp),
        color = Color(0xff242735),
        contentColor = Color.White,
        shadowElevation = 6.dp,
    ) {
        Row(
            Modifier.heightIn(min = 42.dp).padding(horizontal = 14.dp, vertical = 6.dp).semantics {
                liveRegion = LiveRegionMode.Polite
            },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Glyph(
                devices.icon,
                size = 17.dp,
                color = if (active) Color(0xffffb792) else Color(0xffb7c5ff),
            )
            Text(
                label,
                fontSize = 13.sp,
                fontWeight = FontWeight.Medium,
                modifier = Modifier.weight(1f, fill = false),
            )
            Glyph(
                if (active) R.drawable.ic_chevron_down else R.drawable.ic_x,
                size = 15.dp,
                color = Color.White,
            )
        }
    }
}

// Continue showing an explicit way to stop the ordinary tab when a
// different Space or comparison is on screen. Never show the site's
// identity in a different partition.
@Composable
internal fun DeviceStatus(state: BrowserState, modifier: Modifier = Modifier) {
    val owner = state.window?.root ?: state
    val media = owner.media
    val active = state === owner && state.foreground && !state.side.locked
    media.listening?.let { review ->
        LaunchedEffect(review, active) {
            if (active) delay((review.until - SystemClock.elapsedRealtime()).coerceAtLeast(0))
            media.endReview(review)
        }
        if (active)
            DeviceChip(review.devices, "Waiting for the site · Cancel", modifier, false) {
                media.endReview(review)
            }
    }
    media.request?.let { prompt ->
        val dismiss = { media.answer(prompt, false) }
        LaunchedEffect(prompt, active) {
            if (active) delay((prompt.until - SystemClock.elapsedRealtime()).coerceAtLeast(0))
            dismiss()
        }
        if (active)
            key(prompt) {
                DeviceDialog(
                    "Allow ${prompt.devices.title.lowercase()} access?",
                    prompt.review.site.origin,
                    "This permission covers this origin in this tab, including embedded frames from the same origin. Access can continue when you switch tabs. Tap the device indicator to stop access.",
                    "Block",
                    "Allow for this tab",
                    dismiss,
                ) {
                    media.answer(prompt, true)
                }
            }
    }
    media.grant?.let { grant ->
        var stopping by remember(grant, state) { mutableStateOf(false) }
        val current = grant.recording
        val label = if (current != null) "${current.title} on" else "${grant.devices.title} allowed"
        DeviceChip(current ?: grant.devices, label, modifier, true) { stopping = true }
        if (stopping)
            key(grant) {
                DisposableEffect(grant, state) {
                    state.confirmingDeviceStop = true
                    onDispose { state.confirmingDeviceStop = false }
                }
                DeviceDialog(
                    "Stop device access?",
                    if (active) grant.origin else null,
                    "This unloads the page on this device. You’ll lose unsaved changes and cancel any download in progress from this page. The shared tab stays in the sidebar.",
                    "Keep open",
                    "Stop and unload page",
                    { stopping = false },
                ) {
                    owner.stopDevices(grant)
                }
            }
    }
}
