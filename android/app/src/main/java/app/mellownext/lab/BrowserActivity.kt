package app.mellownext.lab

import android.content.Intent
import android.net.ConnectivityManager
import android.os.Build
import android.os.Bundle
import android.view.KeyEvent
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.view.WindowCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import kotlinx.coroutines.*

class BrowserActivity : ComponentActivity() {
    private val app
        get() = application as LabApplication

    internal val owner by
        viewModels<BrowserWindowModel> {
            viewModelFactory { initializer { BrowserWindowModel(app.profiles) } }
        }
    private val partitions
        get() = owner.partitions

    private val model: BrowserState?
        get() = partitions?.current

    private val network = SyncNetwork { partitions?.root?.core?.networkChanged() }
    internal val access = ProtectedAccess(this)
    internal var awake by mutableStateOf(false)
        private set

    private var privateState = false
    private var hiding by mutableStateOf(false)
    private val canvas
        get() = findViewById<android.view.View>(android.R.id.content)

    private var addon: Blocker? by mutableStateOf(null)
    private var showingUi = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        lifecycleScope.launch(Dispatchers.IO) {
            runCatching { UploadCache.directory(applicationContext) }
        }
        if (Build.VERSION.SDK_INT >= 33) setRecentsScreenshotEnabled(false)
        setBrowserContent(
            activeForm = {
                val state = model
                awake &&
                    showingUi &&
                    state != null &&
                    state.comparing == null &&
                    !state.separate &&
                    !access.asking &&
                    state.sheet == null &&
                    !state.revealing &&
                    app.offered.pending == null &&
                    state.current?.forms?.available() == true
            }
        ) {
            val state = model
            val sensitive = access.asking || partitions?.secureWindow() == true
            val busy = owner.busy
            val welcome = owner.welcome
            val profiles = app.profiles
            val choose =
                rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) {
                    if (it != null) owner.connect(true, it)
                }
            var pendingZen by remember { mutableStateOf<ZenPick?>(null) }
            val chooseZen =
                rememberLauncherForActivityResult(remember { PickZenDocuments(ZEN_MAX_FILES) }) {
                    pendingZen = it
                }
            var pendingOpenTabs by remember { mutableStateOf<ZenPick?>(null) }
            val chooseOpenTabs =
                rememberLauncherForActivityResult(remember { PickZenDocuments(1) }) {
                    pendingOpenTabs = it
                }
            LaunchedEffect(pendingZen, state, welcome) {
                val pick = pendingZen
                if (pick != null && state != null && !welcome) {
                    try {
                        if (!state.protectedSpace && !state.side.locked) {
                            when (pick) {
                                is ZenPick.Rejected -> state.message = pick.message
                                is ZenPick.Selected ->
                                    state.imports.reviewDocuments(pick.uris, contentResolver)
                            }
                        }
                    } finally {
                        if (pendingZen === pick) pendingZen = null
                    }
                }
            }
            LaunchedEffect(pendingOpenTabs, state, welcome) {
                val pick = pendingOpenTabs
                if (pick != null && state != null && !welcome) {
                    try {
                        if (
                            !state.protectedSpace &&
                                !state.side.locked &&
                                state.imports.canAddOpenTabs
                        ) {
                            when (pick) {
                                is ZenPick.Rejected -> state.message = pick.message
                                is ZenPick.Selected -> {
                                    pick.uris.singleOrNull()?.let { uri ->
                                        state.imports.addOpenTabsDocument(uri, contentResolver)
                                    }
                                }
                            }
                        }
                    } finally {
                        if (pendingOpenTabs === pick) pendingOpenTabs = null
                    }
                }
            }
            LaunchedEffect(Unit) { owner.connect() }
            LaunchedEffect(Unit) { app.comparisons.reap() }
            LaunchedEffect(state, state?.sites, state?.side?.locked) {
                state?.removeRetiredSites { old, separate -> app.eraseSites(old, separate) }
            }
            LaunchedEffect(awake, sensitive, hiding) {
                if (!awake) return@LaunchedEffect
                // A stale private frame must not be capturable during a switch.
                withFrameNanos {}
                withFrameNanos {}
                if (!awake) return@LaunchedEffect
                if (hiding) {
                    canvas.alpha = 1f
                    hiding = false
                }
                if (!access.asking && partitions?.secureWindow() != true)
                    window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
            }
            LaunchedEffect(awake, partitions, sensitive) {
                while (awake && sensitive) {
                    partitions?.expireProtected(
                        force = false,
                        visible = !access.asking && window.decorView.isShown,
                    )
                    delay(250)
                }
            }
            SideEffect {
                partitions?.states?.forEach { it.foreground = awake && state === it }
            }
            MellowTheme(state?.prefs?.appearance ?: "System") {
                val p = LocalShades.current
                val hidden = state?.side?.locked == true
                val cover = welcome || hidden || state == null
                SideEffect {
                    showingUi =
                        !access.asking &&
                            !access.reviewing &&
                            !cover &&
                            !busy &&
                            owner.link == null &&
                            owner.devices == null
                    val controller = WindowCompat.getInsetsController(window, window.decorView)
                    controller.isAppearanceLightStatusBars = !cover && !p.dark
                    controller.isAppearanceLightNavigationBars = !cover && !p.dark
                }
                Box(Modifier.fillMaxSize().background(if (cover) Color(0xff27344f) else p.top)) {
                    if (access.asking) access.Challenge()
                    else if (cover) {
                        WelcomeScreen(
                            joining = welcome,
                            hidden = hidden,
                            busy = busy,
                            join = { owner.connect(true) },
                            local = {
                                profiles.localOnly = true
                                owner.welcome = false
                            },
                            resume = {
                                if (state != null && hidden) state.mutate { unlock() }
                                else owner.connect()
                            },
                        )
                    } else
                        key(state) {
                            val actions =
                                remember(state) {
                                    MobileActions(
                                        comparisonStores = {
                                            if (
                                                runCatching {
                                                        androidx.webkit.WebViewFeature
                                                            .isFeatureSupported(
                                                                androidx.webkit.WebViewFeature
                                                                    .JS_INJECTION_IN_FRAME_AND_WORLD
                                                            )
                                                    }
                                                    .getOrDefault(false)
                                            )
                                                app.comparisons
                                            else null
                                        },
                                        extension = {
                                            runCatching { app.blocker }
                                                .getOrNull()
                                                ?.also { addon = it }
                                        },
                                        join = { owner.welcome = true },
                                        link = {
                                            addon?.dismiss()
                                            owner.openLink()
                                        },
                                        changeServer = {
                                            addon?.dismiss()
                                            owner.openLink(changeServer = true)
                                        },
                                        recoveryCode = {
                                            addon?.dismiss()
                                            owner.openLink(backup = true)
                                        },
                                        devices = {
                                            addon?.dismiss()
                                            owner.manageDevices()
                                        },
                                        switchProfile = {
                                            addon?.dismiss()
                                            owner.switchProfile()
                                        },
                                        profile = { choose.launch(arrayOf("*/*")) },
                                        zen = {
                                            if (!state.protectedSpace && !state.side.locked) {
                                                runCatching { chooseZen.launch(Unit) }
                                                    .onFailure {
                                                        state.message =
                                                            "No file picker is available."
                                                    }
                                            }
                                        },
                                        addOpenTabs = {
                                            if (
                                                !state.protectedSpace &&
                                                    !state.side.locked &&
                                                    state.imports.canAddOpenTabs
                                            ) {
                                                runCatching { chooseOpenTabs.launch(Unit) }
                                                    .onFailure {
                                                        state.message =
                                                            "No file picker is available."
                                                    }
                                            }
                                        },
                                        protect = { id -> access.request(id) },
                                        createProtected = { title ->
                                            access.request(null, title = title)
                                        },
                                        protectImport = { id ->
                                            state.imports.takeForProtected()?.let { documents ->
                                                access.request(id, snapshots = documents)
                                            }
                                        },
                                        isolate = { id, title ->
                                            if (!owner.busy && !state.separate) {
                                                state.dismiss()
                                                addon?.dismiss()
                                                owner.openIsolated(id, title)
                                            }
                                        },
                                        leave = { if (!owner.busy) partitions?.main() },
                                        otherEdits = { partitions?.hasParkedEdits() == true },
                                        lock = {
                                            addon?.dismiss()
                                            if (state.separate) partitions?.lock(state)
                                            else {
                                                partitions?.clearIsolated()
                                                state.mutate { lock() }
                                            }
                                        },
                                        lab = {
                                            startActivity(
                                                Intent(
                                                        this@BrowserActivity,
                                                        MainActivity::class.java,
                                                    )
                                                    .putExtra("local", true)
                                            )
                                        },
                                    )
                                }
                            // The root Back action can finish the Activity, especially
                            // before Android 12. Leave its live pages in the task when
                            // the user has unsaved work in this or a parked Space.
                            BackHandler(
                                enabled =
                                    !state.separate &&
                                        !busy &&
                                        (state.hasLocalEdits ||
                                            partitions?.hasParkedEdits() == true)
                            ) {
                                if (!moveTaskToBack(true)) {
                                    state.message =
                                        "Use Home to leave Mellow Next open in the background."
                                }
                            }
                            BackHandler(enabled = state.separate && !busy) {
                                actions.leave()
                            }
                            val video = state.fullscreen
                            if (video != null) ImmersiveVideo(window)
                            MobileWindow(
                                state,
                                actions,
                                Modifier.fillMaxSize()
                                    .then(
                                        if (video == null) Modifier.safeDrawingPadding()
                                        else Modifier
                                    )
                                    .imePadding()
                                    .onPreviewKeyEvent { shortcut(it.nativeKeyEvent) },
                            )
                            if (!state.separate) {
                                addon?.let { BlockerPopup(it) }
                                owner.devices?.let { devices ->
                                    LinkedDevicesDialog(
                                        devices,
                                        busy,
                                        owner.deviceError,
                                        owner.deviceNotice,
                                        owner::closeDevices,
                                        owner::manageDevices,
                                    )
                                }
                                owner.link?.let { page ->
                                    if (awake && !busy && owner.linkError == null) {
                                        LaunchedEffect(page, state) {
                                            lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
                                                owner.watchLink(page)
                                            }
                                        }
                                    }
                                    DeviceLinkDialog(
                                        state.core,
                                        page,
                                        busy,
                                        owner.linkError,
                                        owner::dismissLink,
                                    ) { action, value ->
                                        owner.changeLink(page, action, value)
                                    }
                                }
                            }
                            access.Link(state)
                            if (
                                awake &&
                                    !access.reviewing &&
                                    !busy &&
                                    owner.link == null &&
                                    owner.devices == null &&
                                    !state.reviewing &&
                                    state.comparing == null &&
                                    state.current?.links?.current == null &&
                                    state.current?.uploads?.current == null &&
                                    state.downloads.active == null
                            )
                                app.offered.pending?.let { offer ->
                                    val window = partitions ?: return@let
                                    fun current() =
                                        awake &&
                                            !owner.busy &&
                                            partitions === window &&
                                            window.current === state &&
                                            app.offered.pending === offer
                                    key(offer) {
                                        KeepDialog(
                                            state,
                                            offer.address,
                                            dismiss = {
                                                if (app.offered.pending === offer)
                                                    app.offered.clear()
                                            },
                                            window = window,
                                            current = ::current,
                                            protect = { id ->
                                                if (
                                                    current() &&
                                                        access.request(id, link = offer.address)
                                                )
                                                    app.offered.clear()
                                            },
                                        )
                                    }
                                }
                        }
                    if (busy && !cover)
                        Surface(Modifier.fillMaxSize(), color = p.panel.copy(alpha = .85f)) {
                            Box(contentAlignment = Alignment.Center) { CircularProgressIndicator() }
                        }
                }
                owner.failure?.let { message ->
                    AlertDialog(
                        onDismissRequest = { owner.failure = null },
                        title = { Text(message) },
                        confirmButton = {
                            TextButton(onClick = { owner.failure = null }) { Text("OK") }
                        },
                    )
                }
            }
        }
    }

    internal fun secureDisplay() {
        privateState = true
        addon?.dismiss()
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
    }

    private fun hideProtected() {
        if (!access.asking && partitions?.secureWindow() != true) return
        // Hide the old surface synchronously, including in multi-window mode.
        hiding = true
        canvas.alpha = 0f
        access.cancel()
        partitions?.expireProtected(force = true)
    }

    override fun onStart() {
        super.onStart()
        network.start(getSystemService(ConnectivityManager::class.java))
    }

    override fun onStop() {
        network.stop()
        super.onStop()
    }

    override fun onResume() {
        super.onResume()
        partitions?.root?.core?.resumeSync()
        awake = true
        model?.foreground = true
    }

    override fun onPause() {
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        awake = false
        hideProtected()
        model?.foreground = false
        model?.comparing?.hide()
        model?.cancelSwitch()
        model?.tabs?.values?.toList()?.forEach { it.lifecycle(false, false) }
        super.onPause()
    }

    override fun onDestroy() {
        hideProtected()
        super.onDestroy()
    }

    @androidx.annotation.RequiresApi(29)
    override fun onTopResumedActivityChanged(isTopResumedActivity: Boolean) {
        super.onTopResumedActivityChanged(isTopResumedActivity)
        if (!isTopResumedActivity) hideProtected()
    }

    override fun onSaveInstanceState(outState: Bundle) {
        // Never restore a password prompt or the private view hierarchy.
        super.onSaveInstanceState(if (privateState) Bundle() else outState)
    }

    override fun onUserInteraction() {
        super.onUserInteraction()
        model?.let { state ->
            if (state.protectedSpace && !state.core.protectedInput()) partitions?.lock(state)
        }
    }

    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        if (!awake) partitions?.trim(2)
    }

    override fun onKeyShortcut(keyCode: Int, event: KeyEvent): Boolean =
        shortcut(event) || super.onKeyShortcut(keyCode, event)

    private fun shortcut(event: KeyEvent): Boolean {
        if (!showingUi || model?.choosingLink == true || model?.current?.uploads?.current != null)
            return false
        if (
            event.action == KeyEvent.ACTION_DOWN &&
                event.repeatCount == 0 &&
                event.isCtrlPressed &&
                event.isShiftPressed &&
                event.keyCode == KeyEvent.KEYCODE_L &&
                model?.separate == true
        ) {
            model?.let { partitions?.lock(it) }
            return true
        }
        return model?.shortcut(event) == true
    }
}

@Composable
internal fun WelcomeScreen(
    joining: Boolean,
    hidden: Boolean,
    busy: Boolean,
    join: () -> Unit,
    local: () -> Unit,
    resume: () -> Unit,
) {
    Box(Modifier.fillMaxSize().background(Color(0xff27344f)), contentAlignment = Alignment.Center) {
        Image(
            painterResource(R.drawable.stillwater),
            null,
            Modifier.fillMaxSize(),
            contentScale = ContentScale.Crop,
        )
        Box(Modifier.fillMaxSize().background(Color(0x35080f21)))
        Surface(
            Modifier.safeDrawingPadding().padding(20.dp).widthIn(max = 360.dp),
            color = Color(0xf21e2539),
            contentColor = Color.White,
            shape = RoundedCornerShape(26.dp),
            shadowElevation = 17.dp,
        ) {
            Column(
                Modifier.verticalScroll(rememberScrollState())
                    .padding(horizontal = 24.dp, vertical = 28.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                Image(painterResource(R.drawable.mellow), null, Modifier.size(59.dp))
                Text(
                    if (hidden) "Session hidden" else "Mellow Next",
                    fontWeight = FontWeight.SemiBold,
                    fontSize = 24.sp,
                )
                when {
                    busy -> CircularProgressIndicator(color = Color(0xffc7d4ff))
                    joining -> {
                        Text(
                            "Join the same test Space on this device and your Windows PC over Tailscale.",
                            textAlign = TextAlign.Center,
                            lineHeight = 21.sp,
                            fontSize = 15.sp,
                        )
                        Text(
                            "Use test pages only. Avoid signing in or entering private information.",
                            fontSize = 14.sp,
                            color = Color(0xffc4cce1),
                            lineHeight = 20.sp,
                            textAlign = TextAlign.Center,
                        )
                        Button(
                            join,
                            Modifier.fillMaxWidth(),
                            colors =
                                ButtonDefaults.buttonColors(
                                    containerColor = Color(0xffd9e3ff),
                                    contentColor = Color(0xff20294a),
                                ),
                        ) {
                            Text("Join test")
                        }
                        TextButton(local) { Text("Use only on this device", color = Color.White) }
                    }
                    else -> Button(resume) { Text(if (hidden) "Show session" else "Try again") }
                }
            }
        }
    }
}
