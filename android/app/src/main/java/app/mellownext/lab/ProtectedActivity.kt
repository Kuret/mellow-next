package app.mellownext.lab

import android.os.Build
import android.os.Bundle
import android.view.KeyEvent
import android.view.View
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.core.view.WindowCompat
import androidx.lifecycle.lifecycleScope
import app.mellownext.core.*
import kotlinx.coroutines.*

/**
 * Only the local browser can open this non-exported, short-lived window. The launch intent may name
 * a locked Space by its opaque ID, never by URL.
 */
class ProtectedActivity : ComponentActivity() {
    private val app
        get() = application as LabApplication

    private var parentSession: Session? = null
    private var entry: ProtectedEntry? = null
    private var spaceName = ""
    private var snapshot: android.net.Uri? = null
    private var incoming by mutableStateOf<Address?>(null)
    private var browser: BrowserState? by mutableStateOf(null)
    private var working by mutableStateOf(false)
    private var failure by mutableStateOf<String?>(null)
    private var closed by mutableStateOf(false)
    private var serving: Job? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        if (Build.VERSION.SDK_INT >= 33) setRecentsScreenshotEnabled(false)
        enableEdgeToEdge()
        val root = app.profiles.currentSession()
        if (root == null || root.sidebar().locked) {
            finish()
            return
        }
        parentSession = root
        intent.getStringExtra(SPACE)?.let { id ->
            entry =
                root.protectedSpaces().firstOrNull { it.id == id }
                    ?: run {
                        finish()
                        return
                    }
        }
        intent.getStringExtra(NAME)?.let { key ->
            if (entry != null || intent.hasExtra(REVIEW) || intent.hasExtra(KEEP)) {
                finish()
                return
            }
            spaceName =
                app.profiles.takeTitle(root, key)
                    ?: run {
                        finish()
                        return
                    }
        }
        intent.getStringExtra(KEEP)?.let { key ->
            val id = entry?.id
            if (id == null || intent.hasExtra(REVIEW)) {
                finish()
                return
            }
            incoming =
                app.profiles.takeKeep(root, id, key)
                    ?: run {
                        finish()
                        return
                    }
        }
        intent.getStringExtra(REVIEW)?.let { key ->
            snapshot =
                app.profiles.takeZen(root, entry?.id, key)
                    ?: run {
                        finish()
                        return
                    }
        }
        setBrowserContent {
            if (closed) return@setBrowserContent
            val state = browser
            MellowTheme(state?.prefs?.appearance ?: "System") {
                val p = LocalShades.current
                SideEffect {
                    val controller = WindowCompat.getInsetsController(window, window.decorView)
                    controller.isAppearanceLightStatusBars = !p.dark
                    controller.isAppearanceLightNavigationBars = !p.dark
                }
                BackHandler { lockAndFinish() }
                if (state == null)
                    PasswordPrompt(entry, working, failure, ::submit, ::lockAndFinish)
                else if (!state.side.locked) {
                    val actions =
                        remember(state) {
                            MobileActions(
                                factory = { page ->
                                    check(
                                        page.privateContext != null && page.engine == Engine.Gecko
                                    )
                                    GeckoPage(page, app.blocker)
                                },
                                lock = ::lockAndFinish,
                            )
                        }
                    MobileWindow(
                        state,
                        actions,
                        Modifier.fillMaxSize().safeDrawingPadding().imePadding().onPreviewKeyEvent {
                            shortcut(it.nativeKeyEvent)
                        },
                    )
                    incoming?.let { link ->
                        KeepDialog(
                            state,
                            link,
                            dismiss = { incoming = null },
                            protectedLabel = entry?.label,
                            current = {
                                !closed &&
                                    browser === state &&
                                    incoming === link &&
                                    app.profiles.currentSession() === root
                            },
                        )
                    }
                }
            }
        }
    }

    private fun submit(password: String) {
        val root = parentSession ?: return
        if (closed || working || browser != null) return
        val ticket = runCatching { root.beginProtected() }.getOrNull() ?: return lockAndFinish()
        val id = entry?.id
        working = true
        failure = null
        lifecycleScope.launch {
            var opened: Session? = null
            try {
                val state =
                    withContext(Dispatchers.IO) {
                        val child =
                            if (id == null) root.createNamedProtected(ticket, spaceName, password)
                            else root.openProtected(ticket, id, password)
                        opened = child
                        BrowserState(child)
                    }
                if (
                    closed ||
                        app.profiles.currentSession() !== root ||
                        !state.core.protectedActive()
                ) {
                    state.close()
                    lockAndFinish()
                    return@launch
                }
                browser = state
                opened = null
                serving = lifecycleScope.launch { state.serve() }
                snapshot?.let { uri ->
                    snapshot = null
                    lifecycleScope.launch { state.imports.reviewDocument(uri, contentResolver) }
                }
                lifecycleScope.launch {
                    while (!closed) {
                        val displaying =
                            state.foreground &&
                                window.decorView.isShown &&
                                state.panes.any { id ->
                                    state.tabs[id]?.let { it.visible && it.failure == null } == true
                                }
                        if (!state.core.protectedDisplay(displaying)) break
                        delay(250)
                    }
                    lockAndFinish()
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: LabException) {
                failure = e.message ?: "Couldn’t open this Space."
            } catch (_: Exception) {
                failure = "Couldn’t open this Space."
            } finally {
                opened?.let { unused ->
                    runCatching { unused.lock() }
                    unused.close()
                }
                working = false
            }
        }
    }

    private fun lockAndFinish() {
        if (closed) return
        closed = true
        // Hide before starting the exit transition or stopping the renderer.
        window.decorView.visibility = View.INVISIBLE
        val state = browser
        browser = null
        incoming = null
        snapshot = null
        val job = serving
        serving = null
        job?.cancel()
        runCatching { parentSession?.lockProtectedSpaces() }
        parentSession = null
        if (state != null) {
            state.close()
            if (job != null) job.invokeOnCompletion { state.core.close() } else state.core.close()
        }
        if (!isFinishing && !isDestroyed) finish()
    }

    override fun onPause() {
        lockAndFinish()
        super.onPause()
    }

    override fun onDestroy() {
        lockAndFinish()
        super.onDestroy()
    }

    @androidx.annotation.RequiresApi(29)
    override fun onTopResumedActivityChanged(isTopResumedActivity: Boolean) {
        super.onTopResumedActivityChanged(isTopResumedActivity)
        if (!isTopResumedActivity) lockAndFinish()
    }

    override fun onSaveInstanceState(outState: Bundle) {
        // Keep the entire private view hierarchy out of saved activity state.
        super.onSaveInstanceState(Bundle())
    }

    override fun onUserInteraction() {
        super.onUserInteraction()
        if (browser?.core?.protectedInput() == false) lockAndFinish()
    }

    override fun onKeyShortcut(keyCode: Int, event: KeyEvent): Boolean =
        shortcut(event) || super.onKeyShortcut(keyCode, event)

    private fun shortcut(event: KeyEvent): Boolean {
        if (event.action != KeyEvent.ACTION_DOWN || event.repeatCount != 0) return false
        if (event.keyCode == KeyEvent.KEYCODE_L && event.isCtrlPressed && event.isShiftPressed) {
            lockAndFinish()
            return true
        }
        return browser?.shortcut(event) == true
    }

    internal companion object {
        const val SPACE = "space"
        const val NAME = "name"
        const val REVIEW = "review"
        const val KEEP = "keep"
    }
}
