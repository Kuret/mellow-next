package app.mellownext.lab

import android.app.Application
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.mellownext.core.Action
import app.mellownext.core.Session
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.mozilla.geckoview.GeckoRuntimeSettings

/** onConfigurationChanged below passes on each change of the system's light or dark setting. */
internal fun geckoSettings() =
    GeckoRuntimeSettings.Builder()
        .remoteDebuggingEnabled(false)
        .extensionsProcessEnabled(true)
        .isolatedProcessEnabled(true)
        .preferredColorScheme(GeckoRuntimeSettings.COLOR_SCHEME_SYSTEM)
        .build()

open class LabApplication : Application() {
    internal val offered = OfferedLink()

    internal open fun deviceStorage() = AndroidStorage()

    internal val profiles by lazy { BrowserProfiles(this, deviceStorage()) }
    internal val formerBlocker by lazy { FormerBlocker(this) }
    internal open fun createFilters() =
        Filters(
            kotlinx.coroutines.MainScope(),
            { unpackFilters(noBackupFilesDir) { assets.open("$SHIPPED/$it") } },
        )

    internal val filters by lazy { createFilters() }

    /** For a page outside every Space: a Preview or the engine lab. */
    internal fun looseFilter() = filters.loose(profiles::open)

    private val engine = lazy {
        // GeckoView opens its profile here. The owner first hears what gets lost.
        check(!formerBlocker.pending)
        Blocker(org.mozilla.geckoview.GeckoRuntime.create(this, geckoSettings()))
    }
    internal val blocker by engine
    internal val geckoStarted
        get() = engine.isInitialized()

    internal val comparisons by lazy {
        ComparisonStores(
            File(noBackupFilesDir, "comparison-stores"),
            kotlinx.coroutines.MainScope(),
        ) { sites ->
            eraseSites(sites, separate = false)
        }
    }

    override fun onConfigurationChanged(newConfig: android.content.res.Configuration) {
        super.onConfigurationChanged(newConfig)
        if (engine.isInitialized()) blocker.runtime.configurationChanged(newConfig)
    }

    private var active: Session? = null

    @Synchronized
    fun session(): Session {
        active?.let {
            return it
        }
        val profile = File(noBackupFilesDir, "paired.mellow.json").takeIf(File::isFile)
        return Session.open(noBackupFilesDir.absolutePath, profile?.absolutePath).also {
            active = it
        }
    }

    @Synchronized fun joinTrial(): Session = session().joinTrial().also { active = it }

    @Synchronized
    fun pair(uri: android.net.Uri): Session {
        val data = checkNotNull(contentResolver.openInputStream(uri)).use(::readTestProfile)
        val session =
            try {
                Session.importProfile(noBackupFilesDir.absolutePath, data)
            } finally {
                data.fill(0)
            }
        active = session
        return session
    }
}

internal val Pine = Color(0xff205748)
internal val Mint = Color(0xffdbedda)
internal val Paper = Color(0xfffffcf6)
internal val Ink = Color(0xff212c27)
internal val Quiet = Color(0xff53645c)

class MainActivity : ComponentActivity() {
    private val handler = Handler(Looper.getMainLooper())
    private var covered by mutableStateOf(false)
    private var current: Session? = null
    private val expire = Runnable { lock() }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setBrowserContent {
            MaterialTheme(
                colorScheme =
                    lightColorScheme(
                        primary = Pine,
                        onPrimary = Color.White,
                        surface = Paper,
                        background = Paper,
                        onSurface = Ink,
                        secondaryContainer = Mint,
                    )
            ) {
                var ready by remember { mutableStateOf<Session?>(null) }
                var failed by remember { mutableStateOf(false) }
                val app = application as LabApplication
                val scope = rememberCoroutineScope()
                var importing by remember { mutableStateOf(false) }
                var importError by remember { mutableStateOf<String?>(null) }
                fun connect(uri: android.net.Uri?) {
                    if (importing) return
                    importing = true
                    scope.launch {
                        val result =
                            withContext(Dispatchers.IO) {
                                runCatching { if (uri == null) app.joinTrial() else app.pair(uri) }
                            }
                        result
                            .onSuccess { session ->
                                val old = current
                                current = session
                                ready = session
                                if (covered) session.lock()
                                if (old !== session) old?.close()
                            }
                            .onFailure {
                                importError =
                                    if (uri == null)
                                        "Could not join the test. Check that Tailscale is connected and try again."
                                    else "Could not import this test profile."
                            }
                        importing = false
                    }
                }
                val choose =
                    rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri
                        ->
                        if (uri != null) connect(uri)
                    }
                importError?.let { error ->
                    AlertDialog(
                        onDismissRequest = { importError = null },
                        title = { Text(error) },
                        confirmButton = {
                            TextButton(onClick = { importError = null }) { Text("OK") }
                        },
                    )
                }
                LaunchedEffect(Unit) {
                    val session =
                        withContext(Dispatchers.IO) {
                            runCatching { app.session() }.getOrNull()
                        }
                    current = session
                    failed = session == null
                    ready = session
                    if (covered) session?.lock()
                    if (session?.sidebar()?.locked == true) covered = true
                }
                Surface(Modifier.fillMaxSize()) {
                    Box(
                        Modifier.safeDrawingPadding().imePadding(),
                        contentAlignment = Alignment.Center,
                    ) {
                        val session = ready
                        when {
                            failed -> Text("Could not open this test profile.")
                            session == null || importing -> CircularProgressIndicator()
                            covered ->
                                Locked {
                                    if (runCatching { session.unlock() }.isSuccess) {
                                        covered = false
                                        window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
                                        resetTimeout()
                                    }
                                }
                            session.hasTrial() && !intent.getBooleanExtra("local", false) ->
                                JoinTest { connect(null) }
                            else ->
                                key(session) {
                                    MainScreen(session, ::lock) { choose.launch(arrayOf("*/*")) }
                                }
                        }
                    }
                }
            }
        }
    }

    private fun lock() {
        handler.removeCallbacks(expire)
        covered = true
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        current?.let { runCatching { it.lock() } }
    }

    private fun resetTimeout() {
        handler.removeCallbacks(expire)
        handler.postDelayed(expire, 5 * 60 * 1000L)
    }

    override fun onUserInteraction() {
        super.onUserInteraction()
        if (!covered) resetTimeout()
    }

    override fun onResume() {
        super.onResume()
        if (!covered) resetTimeout()
    }

    override fun onPause() {
        lock()
        super.onPause()
    }

    override fun onDestroy() {
        handler.removeCallbacks(expire)
        super.onDestroy()
    }
}

@Composable
private fun JoinTest(join: () -> Unit) {
    Column(
        Modifier.padding(28.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Image(painterResource(R.drawable.mellow), null, Modifier.size(60.dp))
        Text("Mellow Next", color = Pine, fontSize = 26.sp, fontWeight = FontWeight.Bold)
        Text(
            "Join the same test Space on this phone and your Windows PC over Tailscale.",
            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
        )
        Button(onClick = join) { Text("Join test") }
        Text(
            "Use test tabs only. Your existing browser stays separate.",
            color = Quiet,
            fontSize = 14.sp,
            textAlign = androidx.compose.ui.text.style.TextAlign.Center,
        )
    }
}

@Composable
private fun Locked(unlock: () -> Unit) {
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Image(painterResource(R.drawable.mellow), null, Modifier.size(56.dp))
        Text("Test Space locked", fontSize = 23.sp, fontWeight = FontWeight.SemiBold)
        Button(onClick = unlock) { Text("Unlock test Space") }
    }
}

@Composable
private fun MainScreen(session: Session, lock: () -> Unit, pair: () -> Unit) {
    var state by remember { mutableStateOf(session.sidebar()) }
    var selected by remember { mutableStateOf("") }
    var comparing by remember { mutableStateOf(false) }
    var loaded by remember { mutableStateOf<List<LoadedPane>>(emptyList()) }
    val pages = remember { mutableMapOf<String, String>() }
    var message by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    val writer = remember { Dispatchers.IO.limitedParallelism(1) }
    val snack = remember { SnackbarHostState() }
    fun perform(action: Action, target: String, value: String) {
        fun failed(error: Throwable) {
            message = error.message ?: "Could not save this edit."
        }
        val rename =
            if (action == Action.RENAME) {
                runCatching { WindowEdit.Rename(session, target, value) }
                    .getOrElse {
                        failed(it)
                        return
                    }
            } else null
        scope.launch {
            val result =
                withContext(writer) {
                    runCatching { rename?.write(session) ?: session.perform(action, target, value) }
                }
            result
                .onSuccess { next ->
                    val fresh = session.sidebar()
                    if (fresh.rows.any { it.id == next }) selected = next
                    if (action == Action.TAB_ENGINE && value.isNotEmpty()) {
                        loaded = loaded.map {
                            if (it.id == target) it.copy(chromium = value == "Chromium") else it
                        }
                    }
                    state = fresh
                }
                .onFailure(::failed)
        }
    }
    fun open(id: String) {
        val ids = runCatching { session.paneIds(id) }.getOrNull().orEmpty().take(2)
        val panes = ids.mapNotNull { tab ->
            state.rows
                .firstOrNull { it.id == tab }
                ?.let { LoadedPane(it.id, it.requested == "Chromium", it.navigationId) }
        }
        if (panes.isNotEmpty()) {
            loaded = panes
            comparing = true
        }
    }
    LaunchedEffect(session) {
        var previous = 0uL
        while (true) {
            val revision = session.revision()
            if (previous != revision) {
                val fresh = session.sidebar()
                if (fresh.rows.none { it.id == selected }) selected = ""
                if (loaded.isNotEmpty()) {
                    loaded =
                        reconcilePanes(loaded, fresh.rows) { tab ->
                            val evidence = pages[tab]?.let(session::evidence)
                            (evidence?.keystrokes ?: 0u) > 0u
                        }
                    if (loaded.isEmpty()) comparing = false
                }
                state = fresh
                previous = revision
            }
            delay(16)
        }
    }
    LaunchedEffect(message) {
        message?.let {
            snack.showSnackbar(it)
            message = null
        }
    }
    BackHandler(enabled = comparing) { comparing = false }
    Column(Modifier.fillMaxSize()) {
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Image(painterResource(R.drawable.mellow), null, Modifier.size(33.dp))
            Spacer(Modifier.width(10.dp))
            Text("Mellow", fontSize = 22.sp, fontWeight = FontWeight.Bold, color = Pine)
            Spacer(Modifier.weight(1f))
            TextButton(
                onClick = {
                    loaded = emptyList()
                    comparing = !comparing
                }
            ) {
                Text(if (comparing) "Tabs" else "Engines")
            }
            TextButton(onClick = lock) { Text("Lock") }
        }
        Box(Modifier.fillMaxWidth().background(Mint)) {
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 9.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(state.status, color = Pine, fontWeight = FontWeight.SemiBold)
                if (state.pending > 0uL) Text("  ·  ${state.pending} pending", fontSize = 13.sp)
                if (state.conflicts > 0uL)
                    Text("  ·  ${state.conflicts} conflicts", fontSize = 13.sp)
                Spacer(Modifier.weight(1f))
                Text("#${state.sequence}   ${state.trace}", fontSize = 13.sp, color = Quiet)
            }
        }
        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
            val wide = maxWidth >= 820.dp
            Row(Modifier.fillMaxSize()) {
                if (!comparing || wide) {
                    SidebarPanel(
                        state,
                        selected,
                        modifier =
                            if (wide && comparing) Modifier.width(310.dp) else Modifier.weight(1f),
                        select = { selected = it },
                        pair = pair,
                        toggle = { session.setOnline(state.status == "Offline") },
                        open = ::open,
                        perform = ::perform,
                    )
                }
                if (comparing)
                    Box(Modifier.weight(1f)) {
                        EnginePanel(session, loaded, state.rows, pages, ::perform)
                    }
            }
            SnackbarHost(snack, modifier = Modifier.align(Alignment.BottomCenter))
        }
    }
}
