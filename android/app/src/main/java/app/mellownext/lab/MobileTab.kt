package app.mellownext.lab

import android.content.Context
import android.graphics.Bitmap
import android.view.View
import androidx.compose.runtime.*
import app.mellownext.core.Change
import app.mellownext.core.LiveDocument
import app.mellownext.core.Row
import app.mellownext.core.Session
import app.mellownext.core.Visit
import app.mellownext.core.sameWebOrigin
import app.mellownext.core.siteOrigin
import app.mellownext.core.webAddress

internal enum class Engine {
    Gecko,
    Chromium,
}

internal fun engineFor(
    requested: String,
    platform: Engine = Engine.Chromium,
    current: Engine? = null,
) =
    when (requested) {
        "Chromium" -> Engine.Chromium
        "Gecko" -> Engine.Gecko
        "Inherit" -> platform
        else -> current ?: platform
    }

/** The UI holds a renderer only for tabs opened by a local gesture. */
internal interface NativePage {
    val canMute: Boolean
        get() = false

    fun muteOutput(muted: Boolean) = Unit

    fun attach(context: Context): View

    fun release(view: View)

    fun present(visible: Boolean, focused: Boolean)

    fun go(url: String)

    fun stop()

    fun reload()

    fun back()

    fun forward()

    fun find(text: String, backward: Boolean)

    fun close()
}

/** The DOM or WebView supplies a temporary surface, never a new tab or layout. */
internal class Fullscreen(
    val driver: NativePage,
    val view: View?,
    val origin: String,
    val exit: () -> Unit,
)

internal class MobileTab(
    row: Row,
    val engine: Engine,
    private val dispatch: (MobileTab, LiveDocument.(Session) -> Unit) -> Unit,
    private val newTab: (MobileTab, String) -> Unit,
    val sites: MobileSites?,
    val privateContext: String? = null,
    val partition: MobilePartition? = null,
    val downloads: MobileDownloads? = null,
    accessOwner: (MobileTab) -> Boolean = { false },
    val media: MobileMedia? = null,
    private val interaction: () -> Unit = {},
    val comparison: ComparisonChannel? = null,
    private val writeAddress: (MobileTab, LiveDocument.(Session) -> Unit) -> Unit = dispatch,
    /** Without a Space to ask, an engine keeps every page closed. */
    val filter: PageFilter = PageFilter(),
) {
    init {
        // Mellow Checks uses stores of its own, and only ever in a comparison.
        require(sites?.testing != true || comparison != null)
        // A comparison uses the ordinary store of the Space. Never the one of
        // an isolated or protected Space.
        if (comparison != null)
            require(
                sites != null && privateContext == null && partition == null && downloads == null
            )
    }

    val id = row.id
    val openedRevision = row.navigationId
    val document = LiveDocument(Visit(id, row.navigationId, row.url), row.title)
    var driver by mutableStateOf<NativePage?>(null)
    var fullscreen by mutableStateOf<Fullscreen?>(null)
        private set

    fun presentFullscreen(owner: NativePage, view: View?, exit: () -> Unit) {
        val origin = activeOrigin
        comparison?.refuse()
        if (
            comparison != null ||
                !alive ||
                !visible ||
                !focused ||
                recovered ||
                origin == null ||
                driver !== owner ||
                reviewingDevices ||
                links.current != null ||
                questions.current != null ||
                uploads.current != null ||
                downloads?.active?.phase == SavePhase.Review ||
                view?.parent != null ||
                fullscreen != null
        ) {
            exit()
            return
        }
        fullscreen = Fullscreen(owner, view, origin, exit)
    }

    fun fullscreenEnded(owner: NativePage) {
        if (fullscreen?.driver === owner) fullscreen = null
    }

    fun exitFullscreen() {
        val mode = fullscreen ?: return
        fullscreen = null
        runCatching { mode.exit() }
    }

    var muted by mutableStateOf(false)
        private set

    private var appliedMute: Boolean? = null

    private fun syncSound() {
        val surface = driver ?: return
        val silent = muted || !visible
        if (appliedMute != silent) {
            surface.muteOutput(silent)
            appliedMute = silent
        }
    }

    fun mute(value: Boolean) {
        if (!alive || muted == value) return
        muted = value
        syncSound()
    }

    var url by mutableStateOf(row.url)
        private set

    var title by mutableStateOf(row.title)
        private set

    val access = PageAccess(this, accessOwner)
    val forms = PageAutofill(this)
    val links = SiteLinks(this)
    val reviewingDevices
        get() = media?.request?.review?.tab === this

    val questions = SiteQuestions(this)
    val uploads = SiteUploads(this)
    var hasCommit by mutableStateOf(false)
        private set

    private var loaded by mutableStateOf(false)
    val activeOrigin: String?
        get() =
            if (alive && loaded && hasCommit && !loading && failure == null) siteOrigin(url)
            else null

    val canReplace: Boolean
        get() = alive && loaded && !loading && failure == null && !localResult

    var loading by mutableStateOf(true)
    var progress by mutableIntStateOf(0)

    /** Attached while it still loads behind the page it will replace. */
    var behind = false

    /** What a surface shows until the page has drawn on it. */
    var cover = android.graphics.Color.WHITE
    var back by mutableStateOf(false)
    var forward by mutableStateOf(false)
    var icon by mutableStateOf<Bitmap?>(null)
        private set

    private var pixels: SitePixels? = null
    var failure by mutableStateOf<String?>(null)
    var edited by mutableStateOf(false)
        private set

    var addressUnsaved by mutableStateOf(false)
    var pendingAddresses = 0
    val needsRecovery
        get() = edited || addressUnsaved

    var recovered by mutableStateOf(false)
        private set

    var alive = true
        private set

    var visible by mutableStateOf(false)
    var focused = false
    var lastUsed = 0L
    var localResult by mutableStateOf(false)
        private set

    val host
        get() = webAddress(url)?.host ?: ""

    var findText = ""
    // Failure or cancellation only affects implicit loads of this live page.
    var declinedEngine by mutableStateOf<Engine?>(null)

    /** The Space on screen decides, also for an Essential that several Spaces show. */
    fun viewedIn(core: Session, space: String) {
        document.viewedIn(core, space)
        filter.space = space
    }

    private fun send(block: LiveDocument.(Session) -> Unit) {
        if (alive && !recovered) dispatch(this, block)
    }

    fun localAction() {
        send { localAction() }
    }

    fun travel(forward: Boolean) {
        localAction()
        if (forward) driver?.forward() else driver?.back()
    }

    fun userInput() {
        if (!alive) return
        if (focused && partition != null) interaction()
        if (edited) return
        edited = true
        send { userInput() }
    }

    fun started() {
        if (!alive) return
        exitFullscreen()
        access.invalidate()
        links.reset()
        hasCommit = false
        uploads.reset()
        questions.cancel()
        questions.userGesture()
        loaded = false
        loading = true
        failure = null
        progress = 5
        comparison?.started()
    }

    /**
     * `proof` repeats the address of the page that is already here, now that its request turned out
     * to be a GET. Anything else is another document, even at the same address.
     */
    fun committed(
        value: String,
        share: Boolean,
        sameDocument: Boolean = false,
        proof: Boolean = false,
    ) {
        if (!alive) return
        val dest = webAddress(value) ?: return
        val proven = proof && hasCommit && dest.url == url && localResult && share
        if (!sameDocument) exitFullscreen()
        if (!sameDocument || dest.url != url) links.reset()
        val allowed =
            share && (!sameDocument || (hasCommit && !localResult && sameWebOrigin(url, dest.url)))
        if (!sameDocument || dest.url != url || !allowed) access.invalidate()
        if (dest.url != url) {
            uploads.reset()
            questions.cancel()
            if (!sameDocument) {
                edited = false
                icon = null
                pixels = null
                title = dest.host
            }
            url = dest.url
        }
        hasCommit = true
        localResult = !allowed
        comparison?.let {
            if (proven) it.proven()
            else if (!proof) it.address(dest.url, allowed, sameDocument)
        }
        if (recovered) document.recoveredCommit(dest.url, allowed)
        else
            writeAddress(this) {
                if (sameDocument) historyChanged(it, dest.url, allowed)
                else commit(it, dest.url, allowed)
            }
    }

    fun receivedIcon(source: String, raster: SitePixels) {
        if (!alive || !hasCommit || localResult || recovered || url != source || pixels != null)
            return
        val image = raster.bitmap() ?: return
        pixels = raster
        icon = image
        send {
            rememberIcon(it, source, raster.width.toUInt(), raster.height.toUInt(), raster.bgra)
        }
    }

    // The staged document's callbacks cannot write anything until accepted.
    fun saveStagedIcon(core: Session) {
        val raster = pixels ?: return
        document.rememberIcon(core, url, raster.width.toUInt(), raster.height.toUInt(), raster.bgra)
    }

    fun named(source: String, name: String?) {
        if (!alive || name.isNullOrBlank() || webAddress(source)?.url != url) return
        val current = url
        val label = name.trim().take(512)
        title = label
        if (!localResult) send { title(it, current, label) }
    }

    fun finishVisit() {
        if (hasCommit && !localResult && failure == null) send { finish(it, true) }
    }

    fun finished(success: Boolean) {
        if (!alive) return
        if (!success) {
            links.reset()
            questions.cancel()
            uploads.reset()
        }
        loaded = hasCommit && success
        loading = false
        progress = 100
        if (loaded) access.ready() else access.invalidate()
        send { finish(it, success) }
        comparison?.finished()
    }

    fun openLink(link: String) {
        if (comparison != null) {
            // There is no room for another tab. Each pane opens the link itself.
            if (alive && visible && comparison.opens()) webAddress(link)?.let { driver?.go(it.url) }
            else comparison.refuse()
            return
        }
        if (
            alive &&
                visible &&
                focused &&
                !recovered &&
                links.current == null &&
                !reviewingDevices &&
                questions.current == null &&
                uploads.current == null
        )
            webAddress(link)?.let { newTab(this, it.url) }
    }

    fun reconcile(session: Session): Change {
        if (!alive || recovered) return Change.UNCHANGED
        val change = document.change(session)
        // The renderer updates the screen before the serialized writer catches
        // up. A peer can close the tab while a trusted input or POST is queued.
        return if (change == Change.RETIRE && (needsRecovery || localResult)) Change.PRESERVE
        else change
    }

    var previous = false
        private set

    fun recover(previous: Boolean = false) {
        exitFullscreen()
        this.previous = previous
        links.reset()
        access.invalidate()
        uploads.reset()
        questions.cancel()
        downloads?.release(this)
        document.detach()
        document.recoveredCommit(url, hasCommit && !localResult)
        recovered = true
    }

    fun lifecycle(show: Boolean, select: Boolean, candidate: Boolean = false) {
        if (!alive) return
        // A replacement may paint in a hidden view before we commit the
        // engine switch. It can't play audio or ask for user input yet.
        val wasFocused = focused
        visible = show && !candidate
        if (!show) closeUnfiltered()
        focused = visible && select
        forms.update()
        syncSound()
        if (!focused) {
            // The shield can recompose while returning focus to the page.
            // Cancel on actual focus loss, hiding, or a pending native prompt.
            if (wasFocused || !visible || reviewingDevices) media?.cancel(this)
            exitFullscreen()
            links.reset()
            questions.cancel()
        }
        if (show && !focused) uploads.reset()
        driver?.present(show, focused)
    }

    /** Replaces the error page while the rules can't load. */
    var unfiltered by mutableStateOf<UnfilteredPage?>(null)
        private set

    /** Protected Spaces never open a page without rules. */
    val canOpenUnfiltered
        get() =
            alive &&
                !recovered &&
                comparison == null &&
                failure == BLOCKER_FAILED &&
                partition?.protectedSpace != true

    fun openUnfiltered() {
        if (canOpenUnfiltered) unfiltered = UnfilteredPage(url)
    }

    fun closeUnfiltered() {
        unfiltered?.close()
        unfiltered = null
    }

    fun refresh() {
        if (!alive) return
        closeUnfiltered()
        localAction()
        if (failure != null) {
            val old = driver
            driver = null
            appliedMute = null
            old?.close()
            failure = null
            loading = true
        } else driver?.reload()
    }

    fun destroy() {
        if (!alive) return
        closeUnfiltered()
        exitFullscreen()
        access.invalidate()
        alive = false
        comparison?.close()
        links.reset()
        questions.cancel()
        downloads?.release(this)
        driver?.close()
        media?.closed(this)
        driver = null
        uploads.close()
        document.close()
    }
}

internal fun Row.asVisit() = Visit(id, navigationId, url)
