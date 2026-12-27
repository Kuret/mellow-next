package app.mellownext.lab

import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.view.KeyEvent
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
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
import androidx.lifecycle.lifecycleScope
import androidx.webkit.WebViewFeature
import app.mellownext.core.LabException
import kotlinx.coroutines.*

class BrowserActivity : ComponentActivity() {
    private val app
        get() = application as LabApplication

    private var partitions: BrowserPartitions? by mutableStateOf(null)
    private val model: BrowserState?
        get() = partitions?.current

    private var awake by mutableStateOf(false)
    private var addon: Blocker? by mutableStateOf(null)
    private var showingUi = false

    private fun namedWebViews() = runCatching {
        WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)
    }
        .getOrDefault(false)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        lifecycleScope.launch(Dispatchers.IO) {
            runCatching { UploadCache.directory(applicationContext) }
        }
        if (Build.VERSION.SDK_INT >= 33) setRecentsScreenshotEnabled(false)
        setContent {
            val scope = rememberCoroutineScope()
            val profiles = app.profiles
            val state = model
            var failure by remember { mutableStateOf<String?>(null) }
            var busy by remember { mutableStateOf(false) }
            var welcome by remember { mutableStateOf(false) }
            fun connect(pair: Boolean = false, uri: android.net.Uri? = null) {
                if (busy) return
                busy = true
                scope.launch {
                    val chromium = namedWebViews()
                    val result =
                        withContext(Dispatchers.IO) {
                            runCatching {
                                val core = if (pair) profiles.pair(uri) else profiles.open()
                                BrowserState(core, profiles = chromium) to
                                    (core.hasTrial() && !profiles.localOnly)
                            }
                        }
                    result
                        .onSuccess { (next, join) ->
                            partitions = BrowserPartitions(next)
                            welcome = join
                        }
                        .onFailure {
                            failure =
                                when {
                                    !pair -> "Couldn’t open this browser profile."
                                    uri != null -> "Couldn’t import the selected device profile."
                                    else ->
                                        "Couldn’t join the test. Check that Tailscale is connected and try again."
                                }
                        }
                    busy = false
                }
            }
            val choose =
                rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) {
                    if (it != null) connect(true, it)
                }
            var snapshot by remember { mutableStateOf<android.net.Uri?>(null) }
            val chooseZen =
                rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) {
                    snapshot = it
                }
            LaunchedEffect(snapshot, state, welcome) {
                val uri = snapshot
                if (uri != null && state != null && !welcome) {
                    state.imports.review {
                        require(uri.scheme == android.content.ContentResolver.SCHEME_CONTENT)
                        contentResolver.openInputStream(uri)
                    }
                    snapshot = null
                }
            }
            LaunchedEffect(Unit) { connect() }
            partitions?.let { windowState ->
                for (space in windowState.states) key(space) {
                    SideEffect { space.foreground = awake && state === space }
                    LaunchedEffect(space) { space.serve() }
                }
                DisposableEffect(windowState) {
                    onDispose {
                        windowState.close()
                        profiles.release(windowState.root.core)
                    }
                }
            }
            MellowTheme(state?.prefs?.appearance ?: "System") {
                val p = LocalShades.current
                val hidden = state?.side?.locked == true
                val cover = welcome || hidden || state == null
                SideEffect {
                    showingUi = !cover && !busy
                    val controller = WindowCompat.getInsetsController(window, window.decorView)
                    controller.isAppearanceLightStatusBars = !cover && !p.dark
                    controller.isAppearanceLightNavigationBars = !cover && !p.dark
                }
                Box(Modifier.fillMaxSize().background(if (cover) Color(0xff27344f) else p.top)) {
                    if (cover) {
                        WelcomeScreen(
                            joining = welcome,
                            hidden = hidden,
                            busy = busy,
                            join = { connect(true) },
                            local = {
                                profiles.localOnly = true
                                welcome = false
                            },
                            resume = {
                                if (state != null && hidden) state.mutate { unlock() }
                                else connect()
                            },
                        )
                    } else
                        key(state) {
                            val actions =
                                remember(state) {
                                    MobileActions(
                                        extension = {
                                            runCatching { app.blocker }
                                                .getOrNull()
                                                ?.also { addon = it }
                                        },
                                        join = { welcome = true },
                                        profile = { choose.launch(arrayOf("*/*")) },
                                        zen = {
                                            runCatching { chooseZen.launch(arrayOf("*/*")) }
                                                .onFailure {
                                                    state.message = "No file picker is available."
                                                }
                                        },
                                        protect = { id ->
                                            addon?.dismiss()
                                            val intent =
                                                Intent(
                                                    this@BrowserActivity,
                                                    ProtectedActivity::class.java,
                                                )
                                            if (id != null)
                                                intent.putExtra(ProtectedActivity.SPACE, id)
                                            startActivity(intent)
                                        },
                                        isolate = { id, title ->
                                            if (!busy && !state.separate) {
                                                state.dismiss()
                                                addon?.dismiss()
                                                busy = true
                                                scope.launch {
                                                    try {
                                                        partitions?.open(id, title, namedWebViews())
                                                    } catch (e: CancellationException) {
                                                        throw e
                                                    } catch (e: LabException) {
                                                        failure =
                                                            e.message ?: "Couldn’t open this Space."
                                                    } catch (_: Exception) {
                                                        failure = "Couldn’t open this Space."
                                                    } finally {
                                                        busy = false
                                                    }
                                                }
                                            }
                                        },
                                        leave = { if (!busy) partitions?.main() },
                                        otherEdits = { partitions?.hasParkedEdits() == true },
                                        lock = {
                                            addon?.dismiss()
                                            partitions?.clearIsolated()
                                            state.mutate { lock() }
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
                            BackHandler(enabled = state.partition != null && !busy) {
                                actions.leave()
                            }
                            MobileWindow(
                                state,
                                actions,
                                Modifier.fillMaxSize()
                                    .safeDrawingPadding()
                                    .imePadding()
                                    .onPreviewKeyEvent { shortcut(it.nativeKeyEvent) },
                            )
                            if (!state.separate) addon?.let { BlockerPopup(it) }
                            if (
                                awake &&
                                    !busy &&
                                    !state.imports.showing &&
                                    state.current?.uploads?.current == null &&
                                    state.downloads.active == null
                            )
                                app.offered.link?.let { offer ->
                                    KeepDialog(state, offer, app.offered::clear)
                                }
                        }
                    if (busy && !cover)
                        Surface(Modifier.fillMaxSize(), color = p.panel.copy(alpha = .85f)) {
                            Box(contentAlignment = Alignment.Center) { CircularProgressIndicator() }
                        }
                }
                failure?.let { message ->
                    AlertDialog(
                        onDismissRequest = { failure = null },
                        title = { Text(message) },
                        confirmButton = {
                            TextButton(onClick = { failure = null }) { Text("OK") }
                        },
                    )
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        awake = true
        window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
    }

    override fun onPause() {
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        awake = false
        model?.cancelSwitch()
        model?.tabs?.values?.toList()?.forEach { it.lifecycle(false, false) }
        super.onPause()
    }

    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        if (!awake) partitions?.trim(2)
    }

    override fun onKeyShortcut(keyCode: Int, event: KeyEvent): Boolean =
        shortcut(event) || super.onKeyShortcut(keyCode, event)

    private fun shortcut(event: KeyEvent): Boolean {
        if (!showingUi || model?.current?.uploads?.current != null) return false
        if (
            event.action == KeyEvent.ACTION_DOWN &&
                event.repeatCount == 0 &&
                event.isCtrlPressed &&
                event.isShiftPressed &&
                event.keyCode == KeyEvent.KEYCODE_L &&
                model?.partition != null
        ) {
            partitions?.main()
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
