package app.mellownext.lab

import android.net.Uri
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import app.mellownext.core.webAddress
import java.io.File
import kotlinx.coroutines.*
import org.mozilla.geckoview.*

// A single GeckoRuntime owns the extension even after the visible pane closes.
// Never open an isolated test page while it may be able to enumerate the tab.
internal class Blocker(val runtime: GeckoRuntime, private val cacheDir: File) :
    WebExtensionController.PromptDelegate,
    WebExtension.ActionDelegate,
    WebExtension.TabDelegate,
    WebExtension.SessionTabDelegate,
    WebExtensionController.AddonManagerDelegate,
    WebExtensionController.ExtensionProcessDelegate {
    private val controller = runtime.webExtensionController
    val navigation by lazy {
        controller.ensureBuiltIn(
            "resource://android/assets/navigation/",
            "navigation@mellownext.app",
        )
    }
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val tabs = BlockerTabs<GeckoSession>({ it.isOpen }, controller::setTabActive, ::dismiss)
    private val active
        get() = tabs.active

    private var requested: WebExtension.Action? = null
    private var defaults by mutableStateOf<WebExtension.Action?>(null)
    private val actions = mutableStateMapOf<GeckoSession, WebExtension.Action>()
    private var installing = false
    var extension by mutableStateOf<WebExtension?>(null)
        private set

    var busy by mutableStateOf(true)
        private set

    var message by mutableStateOf("")
        private set

    var popup by mutableStateOf<GeckoSession?>(null)
        private set

    var inspected by mutableStateOf(false)
        private set

    var inspectionFailed by mutableStateOf(false)
        private set

    var ready by mutableStateOf(false)
        private set

    var stopped by mutableStateOf(false)
        private set

    fun canControl(page: MobileTab) = tabs.target(page) != null

    fun badge(page: MobileTab) = tabs.target(page)?.let { actions[it]?.badgeText }

    val running: Boolean
        get() =
            extension?.let {
                it.trusted() && it.metaData.enabled && it.metaData.disabledFlags == 0
            } == true && !stopped

    private fun WebExtension.trusted() =
        id == UBO &&
            !metaData.temporary &&
            (metaData.signedState == WebExtension.SignedStateFlags.SIGNED ||
                metaData.signedState == WebExtension.SignedStateFlags.PRIVILEGED) &&
            metaData.blocklistState == WebExtension.BlocklistStateFlags.NOT_BLOCKED

    init {
        controller.setAddonManagerDelegate(this)
        controller.setExtensionProcessDelegate(this)
        controller.promptDelegate = this
        controller
            .list()
            .accept(
                { extensions ->
                    val installed = extensions.orEmpty().firstOrNull { it.id == UBO }
                    if (installed != null) configure(installed)
                    inspected = true
                    busy = false
                },
                {
                    inspectionFailed = true
                    inspected = true
                    message = "Couldn’t check installed extensions."
                    busy = false
                },
            )
    }

    private fun configure(addon: WebExtension) {
        if (addon.id != UBO) return
        extension = addon
        if (!addon.trusted() || !addon.metaData.enabled || addon.metaData.disabledFlags != 0) {
            message = "uBlock Origin is installed but unavailable. Gecko tracking protection is on."
            ready = false
            useProtection()
            return
        }
        addon.setActionDelegate(this)
        addon.setTabDelegate(this)
        tabs.sessions.forEach { bind(it, addon) }
        useProtection()
    }

    private fun bind(tab: GeckoSession, addon: WebExtension) {
        tab.webExtensionController.setActionDelegate(addon, this)
        tab.webExtensionController.setTabDelegate(addon, this)
    }

    private fun useProtection() {
        tabs.sessions
            .filter { it.isOpen }
            .forEach { it.settings.useTrackingProtection = !(running && ready) }
    }

    override fun onReady(extension: WebExtension) {
        if (extension.id != UBO) return
        stopped = false
        ready = true
        configure(extension)
    }

    override fun onDisabled(extension: WebExtension) {
        if (extension.id == UBO) {
            ready = false
            configure(extension)
        }
    }

    override fun onUninstalled(extension: WebExtension) {
        if (extension.id == UBO) forget()
    }

    override fun onDisabledProcessSpawning() {
        stopped = true
        ready = false
        useProtection()
        message = "The extension process stopped. Gecko tracking protection is on."
    }

    fun restart() {
        controller.enableExtensionProcessSpawning()
        message = "Restarting extensions…"
    }

    fun beforeFirstRequest(complete: (Boolean) -> Unit): Job = scope.launch {
        val permitted = awaitGeckoProtection {
            geckoProtection(inspected, inspectionFailed, running, ready)
        }
        ensureActive()
        complete(permitted)
    }

    fun attach(tab: GeckoSession, page: MobileTab? = null) {
        tab.settings.useTrackingProtection = !(running && ready)
        tabs.attach(tab, page)
        if (running) extension?.let { bind(tab, it) }
    }

    fun activate(tab: GeckoSession) = tabs.activate(tab)

    fun detach(tab: GeckoSession) {
        actions.remove(tab)
        tabs.detach(tab)
    }

    fun install() {
        if (busy || !inspected || inspectionFailed || extension != null) return
        busy = true
        message = ""
        scope.launch {
            val file = runCatching {
                withContext(Dispatchers.IO) { downloadBlocker(cacheDir) }
            }
                .getOrNull()
            if (file == null) {
                busy = false
                message = "Couldn’t download or verify uBlock Origin."
                return@launch
            }
            installing = true
            fun complete(addon: WebExtension?) {
                file.delete()
                busy = false
                installing = false
                if (addon != null && addon.trusted() && addon.metaData.version == UBO_VERSION) {
                    configure(addon)
                    message = "uBlock Origin is installed. Reload open pages to apply its filters."
                } else message = "Couldn’t install uBlock Origin."
            }
            runCatching {
                controller
                    .install(
                        Uri.fromFile(file).toString(),
                        WebExtensionController.INSTALLATION_METHOD_FROM_FILE,
                    )
                    .accept({ complete(it) }, { complete(null) })
            }
                .onFailure { complete(null) }
        }
    }

    override fun onInstallPromptRequest(
        extension: WebExtension,
        permissions: Array<out String>,
        origins: Array<out String>,
        dataCollectionPermissions: Array<out String>,
    ): GeckoResult<WebExtension.PermissionPromptResponse> {
        val allowed =
            installing &&
                extension.trusted() &&
                extension.metaData.version == UBO_VERSION &&
                dataCollectionPermissions.all { it == "none" }
        return GeckoResult.fromValue(WebExtension.PermissionPromptResponse(allowed, false, false))
    }

    override fun onUpdatePrompt(
        extension: WebExtension,
        permissions: Array<out String>,
        origins: Array<out String>,
        dataCollectionPermissions: Array<out String>,
    ): GeckoResult<AllowOrDeny> {
        // Never silently accept a broader grant.
        return GeckoResult.fromValue(AllowOrDeny.DENY)
    }

    fun update() {
        val addon = extension ?: return
        busy = true
        controller
            .update(addon)
            .accept(
                { next ->
                    if (next != null) configure(next)
                    message = if (next == null) "Up to date" else "Update installed"
                    busy = false
                },
                {
                    message = "Couldn’t update uBlock Origin."
                    busy = false
                },
            )
    }

    private fun forget() {
        dismiss()
        extension = null
        defaults = null
        actions.clear()
        ready = false
        message = ""
        useProtection()
    }

    fun remove() {
        val addon = extension ?: return
        dismiss()
        busy = true
        controller
            .uninstall(addon)
            .accept(
                {
                    forget()
                    busy = false
                },
                {
                    message = "Couldn’t remove uBlock Origin."
                    busy = false
                },
            )
    }

    fun show(page: MobileTab? = null) {
        if (!running) return
        val tab = tabs.select(page) ?: return
        val global = defaults
        val specific = actions[tab]
        val action = if (global == null) specific else specific?.withDefault(global) ?: global
        if (action == null || action.enabled == false)
            message = "uBlock Origin isn’t available on this tab."
        else {
            requested = action
            action.click()
        }
    }

    override fun onBrowserAction(
        extension: WebExtension,
        session: GeckoSession?,
        action: WebExtension.Action,
    ) {
        if (extension.id != UBO) return
        if (session == null) defaults = action
        else if (session in tabs.sessions) actions[session] = action
    }

    fun dismiss() {
        requested = null
        val old = popup
        popup = null
        if (old?.isOpen == true) old.close()
        if (old != null) active?.takeIf { it.isOpen }?.let { controller.setTabActive(it, true) }
    }

    private fun createPopup(open: Boolean): GeckoResult<GeckoSession>? {
        if (!running || active?.let(tabs::available) != true) return null
        dismiss()
        val window = GeckoSession()
        extension?.let { window.webExtensionController.setTabDelegate(it, this) }
        window.permissionDelegate = WebMediaPolicy
        window.navigationDelegate =
            object : GeckoSession.NavigationDelegate {
                override fun onLoadRequest(
                    session: GeckoSession,
                    request: GeckoSession.NavigationDelegate.LoadRequest,
                ): GeckoResult<AllowOrDeny> {
                    return GeckoResult.fromValue(
                        if (ownPage(request.uri)) AllowOrDeny.ALLOW else AllowOrDeny.DENY
                    )
                }
            }
        window.contentDelegate =
            object : GeckoSession.ContentDelegate {
                override fun onCloseRequest(session: GeckoSession) {
                    if (session === popup) dismiss()
                }
            }
        if (open) window.open(runtime)
        popup = window
        return GeckoResult.fromValue(window)
    }

    private fun ownPage(link: String?): Boolean {
        val base = extension?.metaData?.baseUrl ?: return false
        return base.startsWith("moz-extension://") &&
            link?.startsWith(base.trimEnd('/') + "/") == true
    }

    fun logger(page: MobileTab) {
        val url = loggerUrl(extension?.metaData?.baseUrl) ?: return
        if (!running || tabs.select(page) == null) return
        openPanel(url)
    }

    fun options(page: MobileTab) {
        if (running && tabs.select(page) != null) extension?.let(::onOpenOptionsPage)
    }

    override fun onOpenOptionsPage(extension: WebExtension) {
        if (!extension.trusted()) return
        extension.metaData.optionsPageUrl?.let(::openPanel)
    }

    private fun openPanel(url: String) {
        if (ownPage(url) && createPopup(true) != null) popup?.loadUri(url)
    }

    override fun onUpdateTab(
        extension: WebExtension,
        session: GeckoSession,
        details: WebExtension.UpdateTabDetails,
    ): GeckoResult<AllowOrDeny> {
        val url = details.url
        val allowed =
            extension.trusted() &&
                running &&
                (session === popup && (url == null || ownPage(url)) ||
                    session === active &&
                        tabs.available(session) &&
                        (url == null || webAddress(url) != null))
        if (allowed && session === active && details.active == true) {
            dismiss()
            controller.setTabActive(session, true)
            session.setFocused(true)
        }
        return GeckoResult.fromValue(if (allowed) AllowOrDeny.ALLOW else AllowOrDeny.DENY)
    }

    override fun onCloseTab(
        extension: WebExtension?,
        session: GeckoSession,
    ): GeckoResult<AllowOrDeny> {
        val allowed = extension?.trusted() == true && session === popup
        if (allowed) popup = null
        return GeckoResult.fromValue(if (allowed) AllowOrDeny.ALLOW else AllowOrDeny.DENY)
    }

    override fun onTogglePopup(
        extension: WebExtension,
        action: WebExtension.Action,
    ): GeckoResult<GeckoSession>? {
        // Gecko resolves the popup URL asynchronously after action.click().
        if (action !== requested || !extension.trusted()) return null
        requested = null
        return createPopup(true)
    }

    override fun onOpenPopup(extension: WebExtension, action: WebExtension.Action) =
        if (extension.trusted()) createPopup(true) else null

    override fun onNewTab(
        source: WebExtension,
        details: WebExtension.CreateTabDetails,
    ): GeckoResult<GeckoSession>? {
        if (!source.trusted() || !ownPage(details.url)) return null
        return createPopup(false)
    }
}

@Composable
internal fun BlockerButtons(blocker: Blocker) {
    var consent by remember { mutableStateOf(false) }
    val addon = blocker.extension
    if (addon == null) {
        TextButton(onClick = { consent = true }, enabled = blocker.inspected && !blocker.busy) {
            Text("Install uBO")
        }
    } else {
        TextButton(onClick = { blocker.show() }, enabled = !blocker.busy) {
            Text("uBO ${addon.metaData.version}")
        }
        TextButton(onClick = blocker::update, enabled = !blocker.busy) { Text("Update") }
        TextButton(onClick = blocker::remove, enabled = !blocker.busy) { Text("Remove") }
    }
    if (consent) BlockerConsent(blocker) { consent = false }
    BlockerPopup(blocker)
}

@Composable
internal fun BlockerConsent(blocker: Blocker, dismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = { dismiss() },
        title = { Text("Install uBlock Origin?") },
        text = {
            Text(
                "The signed uBlock Origin extension can read and change pages, inspect tabs and block requests in ordinary Spaces. It has no access to private GeckoView tabs."
            )
        },
        confirmButton = {
            TextButton(
                onClick = {
                    dismiss()
                    blocker.install()
                }
            ) {
                Text("Install")
            }
        },
        dismissButton = { TextButton(onClick = { dismiss() }) { Text("Cancel") } },
    )
}

@Composable
internal fun BlockerPopup(blocker: Blocker) {
    blocker.popup?.let { session ->
        key(session) {
            Dialog(
                onDismissRequest = blocker::dismiss,
                properties = DialogProperties(usePlatformDefaultWidth = false),
            ) {
                Surface(Modifier.fillMaxSize().padding(10.dp)) {
                    Column {
                        TextButton(onClick = blocker::dismiss) { Text("Close uBlock Origin") }
                        AndroidView(
                            factory = { context ->
                                GeckoSurface(context).also {
                                    it.setViewBackend(GeckoView.BACKEND_TEXTURE_VIEW)
                                    it.setSession(session)
                                }
                            },
                            modifier = Modifier.fillMaxSize(),
                            onRelease = { it.releaseSession() },
                        )
                    }
                }
            }
        }
    }
}
