package app.mellownext.lab

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import org.mozilla.geckoview.*

private const val UBO = "uBlock0@raymondhill.net"
private const val SIGNED_PACKAGE =
    "https://addons.mozilla.org/firefox/downloads/file/5456990/ublock_origin-1.78.2.xpi"

// A single GeckoRuntime owns the extension even after the visible pane closes.
// Never open an isolated test page while it may be able to enumerate the tab.
internal class Blocker(val runtime: GeckoRuntime) :
    WebExtensionController.PromptDelegate, WebExtension.ActionDelegate, WebExtension.TabDelegate {
    private val controller = runtime.webExtensionController
    private var active: GeckoSession? = null
    private var defaults: WebExtension.Action? = null
    private val tabs = linkedSetOf<GeckoSession>()
    private val actions = mutableMapOf<GeckoSession, WebExtension.Action>()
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

    init {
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
                    message = "Could not check installed extensions."
                    busy = false
                },
            )
    }

    private fun configure(addon: WebExtension) {
        if (addon.id != UBO) return
        extension = addon
        addon.setActionDelegate(this)
        addon.setTabDelegate(this)
        tabs.forEach { it.webExtensionController.setActionDelegate(addon, this) }
    }

    fun attach(tab: GeckoSession) {
        tabs.add(tab)
        extension?.let { tab.webExtensionController.setActionDelegate(it, this) }
        if (active == null) activate(tab)
    }

    fun activate(tab: GeckoSession) {
        if (tab !in tabs || tab === active) return
        dismiss()
        active?.takeIf { it.isOpen }?.let { controller.setTabActive(it, false) }
        active = tab
        controller.setTabActive(tab, true)
    }

    fun detach(tab: GeckoSession) {
        tabs.remove(tab)
        actions.remove(tab)
        if (active !== tab) return
        active = null
        dismiss()
        if (tab.isOpen) controller.setTabActive(tab, false)
        tabs.firstOrNull { it.isOpen }?.let(::activate)
    }

    fun install() {
        if (busy || !inspected || extension != null || active == null) return
        installing = true
        busy = true
        message = ""
        controller
            .install(SIGNED_PACKAGE, WebExtensionController.INSTALLATION_METHOD_MANAGER)
            .accept(
                { result ->
                    installing = false
                    busy = false
                    if (result != null && result.id == UBO) {
                        configure(result)
                        active?.reload()
                    } else message = "Could not install uBlock Origin."
                },
                {
                    installing = false
                    busy = false
                    message = "Could not install the signed add-on."
                },
            )
    }

    override fun onInstallPromptRequest(
        extension: WebExtension,
        permissions: Array<out String>,
        origins: Array<out String>,
        dataCollectionPermissions: Array<out String>,
    ): GeckoResult<WebExtension.PermissionPromptResponse> {
        val allowed =
            installing && active != null && extension.id == UBO && !extension.metaData.temporary
        return GeckoResult.fromValue(WebExtension.PermissionPromptResponse(allowed, false, false))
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
                    message = "Could not update the add-on."
                    busy = false
                },
            )
    }

    fun remove() {
        val addon = extension ?: return
        dismiss()
        busy = true
        controller
            .uninstall(addon)
            .accept(
                {
                    extension = null
                    defaults = null
                    actions.clear()
                    message = ""
                    busy = false
                },
                {
                    message = "Could not remove the add-on."
                    busy = false
                },
            )
    }

    fun show() {
        val tab = active ?: return
        controller.setTabActive(tab, true)
        val global = defaults
        val specific = actions[tab]
        val action = if (global == null) specific else specific?.withDefault(global) ?: global
        if (action == null) message = "The extension action is unavailable." else action.click()
    }

    override fun onBrowserAction(
        extension: WebExtension,
        session: GeckoSession?,
        action: WebExtension.Action,
    ) {
        if (extension.id != UBO) return
        if (session == null) defaults = action else if (session in tabs) actions[session] = action
    }

    fun dismiss() {
        val old = popup
        popup = null
        if (old?.isOpen == true) old.close()
    }

    private fun createPopup(open: Boolean): GeckoResult<GeckoSession>? {
        if (active == null) return null
        dismiss()
        val window = GeckoSession()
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

    override fun onTogglePopup(extension: WebExtension, action: WebExtension.Action) =
        createPopup(true)

    override fun onOpenPopup(extension: WebExtension, action: WebExtension.Action) =
        createPopup(true)

    override fun onNewTab(
        source: WebExtension,
        details: WebExtension.CreateTabDetails,
    ): GeckoResult<GeckoSession>? {
        val base = source.metaData.baseUrl
        if (
            source.id != UBO ||
                !base.startsWith("moz-extension://") ||
                details.url?.startsWith(base) != true
        )
            return null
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
        TextButton(onClick = blocker::show, enabled = !blocker.busy) {
            Text("uBO ${addon.metaData.version}")
        }
        TextButton(onClick = blocker::update, enabled = !blocker.busy) { Text("Update") }
        TextButton(onClick = blocker::remove, enabled = !blocker.busy) { Text("Remove") }
    }
    if (consent) {
        AlertDialog(
            onDismissRequest = { consent = false },
            title = { Text("Install uBlock Origin?") },
            text = {
                Text(
                    "The signed Firefox add-on can read and change pages, inspect tabs and block requests in this test profile. Isolated Gecko pages stay unavailable until you remove it."
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        consent = false
                        blocker.install()
                    }
                ) {
                    Text("Install")
                }
            },
            dismissButton = { TextButton(onClick = { consent = false }) { Text("Cancel") } },
        )
    }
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
                                GeckoView(context).also { it.setSession(session) }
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
