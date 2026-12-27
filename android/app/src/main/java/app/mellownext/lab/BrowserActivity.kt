package app.mellownext.lab

import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.view.KeyEvent
import android.view.WindowManager
import androidx.activity.ComponentActivity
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
import kotlinx.coroutines.*

class BrowserActivity : ComponentActivity() {
    private val app
        get() = application as LabApplication

    private var model: BrowserState? by mutableStateOf(null)
    private var awake by mutableStateOf(false)
    private var addon: Blocker? by mutableStateOf(null)
    private var showingUi = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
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
                    val result =
                        withContext(Dispatchers.IO) {
                            runCatching {
                                val core = if (pair) profiles.pair(uri) else profiles.open()
                                BrowserState(core) to (core.hasTrial() && !profiles.localOnly)
                            }
                        }
                    result
                        .onSuccess { (next, join) ->
                            model = next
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
            if (state != null)
                key(state) {
                    SideEffect { state.foreground = awake }
                    LaunchedEffect(state) { state.serve() }
                    DisposableEffect(state) {
                        onDispose {
                            state.close()
                            profiles.release(state.core)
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
                                        lock = {
                                            addon?.dismiss()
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
                            MobileWindow(
                                state,
                                actions,
                                Modifier.fillMaxSize()
                                    .safeDrawingPadding()
                                    .imePadding()
                                    .onPreviewKeyEvent { shortcut(it.nativeKeyEvent) },
                            )
                            addon?.let { BlockerPopup(it) }
                            if (awake && !busy && !state.imports.showing)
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
        if (!awake) model?.trim(2)
    }

    override fun onKeyShortcut(keyCode: Int, event: KeyEvent): Boolean =
        shortcut(event) || super.onKeyShortcut(keyCode, event)

    private fun shortcut(event: KeyEvent): Boolean {
        val state = model
        if (
            showingUi &&
                state != null &&
                !state.imports.showing &&
                event.action == KeyEvent.ACTION_DOWN &&
                event.repeatCount == 0
        ) {
            if (event.isCtrlPressed && !event.isAltPressed) {
                when (event.keyCode) {
                    KeyEvent.KEYCODE_T ->
                        if (event.isShiftPressed) state.restore() else state.show(Card.New)
                    KeyEvent.KEYCODE_L,
                    KeyEvent.KEYCODE_K ->
                        state.show(if (state.row != null) Card.Address else Card.New)
                    KeyEvent.KEYCODE_F -> state.show(Card.Find)
                    KeyEvent.KEYCODE_H -> state.show(Card.History)
                    KeyEvent.KEYCODE_W ->
                        if (state.sheet != null) state.dismiss() else state.closeTab(state.selected)
                    KeyEvent.KEYCODE_N ->
                        state.show(
                            if (event.isShiftPressed) Card.NewSpace else Card.NewFolder,
                            state.side.spaceId,
                        )
                    KeyEvent.KEYCODE_COMMA -> state.show(Card.Settings)
                    KeyEvent.KEYCODE_R -> state.reload()
                    KeyEvent.KEYCODE_B ->
                        if (state.wide) state.preferences { it.copy(compact = !it.compact) }
                        else state.revealing = !state.revealing
                    else -> return false
                }
                return true
            }
            if (
                event.keyCode == KeyEvent.KEYCODE_ESCAPE && (state.revealing || state.sheet != null)
            )
                return state.back()
        }
        return false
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
