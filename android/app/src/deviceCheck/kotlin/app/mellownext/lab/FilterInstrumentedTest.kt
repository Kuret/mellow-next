package app.mellownext.lab

import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.util.Log
import android.widget.FrameLayout
import androidx.activity.ComponentActivity
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import app.mellownext.core.Action
import app.mellownext.core.Session
import java.io.File
import java.net.InetAddress
import java.net.ServerSocket
import java.util.Collections
import kotlin.concurrent.thread
import kotlin.coroutines.resume
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.mozilla.geckoview.GeckoResult
import org.mozilla.geckoview.WebExtension
import org.mozilla.geckoview.WebExtensionController

/** Counts what really arrives. */
private class Site : AutoCloseable {
    private val socket = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
    val requests: MutableList<String> = Collections.synchronizedList(mutableListOf())
    val signedIn: MutableList<String> = Collections.synchronizedList(mutableListOf())
    val port
        get() = socket.localPort

    init {
        thread(isDaemon = true) {
            while (!socket.isClosed) {
                val client = runCatching { socket.accept() }.getOrNull() ?: break
                thread(isDaemon = true) { runCatching { client.use(::answer) } }
            }
        }
    }

    private fun answer(client: java.net.Socket) {
        val head = client.getInputStream().bufferedReader().lineSequence().takeWhile { it.isNotEmpty() }.toList()
        val path = head.first().split(' ')[1]
        requests += path
        if (head.any { it.startsWith("Cookie:", ignoreCase = true) }) signedIn += path
        val script = path.endsWith(".js")
        val body =
            if (path == "/abilities") ABILITIES
            else if (path == "/styles") STYLES
            else if (script) "window.loaded = (window.loaded || []).concat('$path')"
            else
                """<!doctype html><meta name=viewport content="width=device-width"><title>start</title>
                <div class=sample-ad>Ad</div>
                <script src="http://127.0.0.1:$port/plain.js"></script>
                <script src="http://127.0.0.1:$port/marker-orchard.js"></script>
                <script>document.title = (window.loaded || []).join(' ') + ' ' +
                  getComputedStyle(document.querySelector('.sample-ad')).display
                  if (location.pathname === '/leave') setTimeout(() => location.href = '/next', 600)</script>"""
        val type = if (script) "text/javascript" else "text/html"
        val bytes = body.toByteArray()
        client
            .getOutputStream()
            .write(
                ("HTTP/1.1 200 OK\r\nContent-Type: $type; charset=utf-8\r\nCache-Control: no-store\r\n" +
                        "Set-Cookie: visit=1; Max-Age=600\r\n" +
                        "Content-Length: ${bytes.size}\r\nConnection: close\r\n\r\n")
                    .toByteArray() + bytes
            )
    }

    fun page(name: String = "page") = "http://127.0.0.1:$port/$name"

    fun seen(path: String) = requests.count { it == "/$path" }

    override fun close() = socket.close()
}

/** Reports what a page notices of each kind of rule. */
private const val ABILITIES =
    """<!doctype html><title>start</title><script>window.early = window.mellowFlag === true</script>
<div id=c class=sample-ad>Ad</div><div id=p class=sample-box>Sponsored</div><img src="/csp.png">
<script>
let replaced = 'none'
const script = document.createElement('script')
script.onload = () => replaced = 'true'
script.onerror = () => replaced = 'false'
script.src = '/replace-me.js'
document.head.append(script)
try { new WebSocket('ws://' + location.host + '/socket') } catch {}
fetch('/param?keep=1&track=1').catch(() => {})
const hidden = id => getComputedStyle(document.getElementById(id)).display === 'none'
setTimeout(() => fetch('/result?' + [early, hidden('c'), hidden('p'), replaced].join()), 2500)
</script>"""

/** The script for a world of its own, with a stand-in for the app. Older WebViews lack such a world. */
private val STYLES =
    """<!doctype html><title>start</title>
<script>const sent = []; window.mellowBlocker = { postMessage: m => sent.push(JSON.parse(m)) }</script>
<script>${ChromiumStyles.SCRIPT}</script><div id=top class="ad-box wide">Ad</div><script>
setTimeout(() => {
  const late = document.createElement('p')
  late.className = 'late-ad'
  late.id = 'late'
  document.body.append(late)
  document.getElementById('top').classList.add('turned')
}, 150)
setTimeout(() => {
  mellowHide('.ad-box{display:none!important}')
  const names = key => sent.flatMap(m => m[key] || []).sort().join('.')
  const first = !sent[0].classes && sent[0].url === location.href
  fetch('/names?' + [first, names('classes'), names('ids'),
    getComputedStyle(document.getElementById('top')).display].join())
}, 900)
</script>"""

/** Real engines, the built-in extension and the shared core, with a site on this device. */
@RunWith(AndroidJUnit4::class)
class FilterInstrumentedTest {
    private val tools = InstrumentationRegistry.getInstrumentation()
    private val app = tools.targetContext.applicationContext as LabApplication
    private val site = Site()
    private lateinit var scenario: ActivityScenario<ComponentActivity>
    private lateinit var frame: FrameLayout
    private lateinit var folder: File
    private lateinit var core: Session
    private lateinit var spaces: BrowserPartitions

    @Before
    fun open() {
        scenario = ActivityScenario.launch(ComponentActivity::class.java)
        folder = File(app.cacheDir, "filters-" + SystemClock.uptimeMillis()).apply { mkdirs() }
        core = Session.open(folder.path, null)
        scenario.onActivity {
            frame = FrameLayout(it)
            it.setContentView(frame)
            spaces =
                BrowserPartitions(BrowserState(core, profiles = canCheck(Engine.Chromium)), filters = app.filters)
        }
    }

    @After
    fun close() {
        scenario.onActivity { spaces.close() }
        scenario.close()
        core.close()
        folder.deleteRecursively()
        site.close()
    }

    private fun main(task: suspend CoroutineScope.() -> Unit) {
        runBlocking(Dispatchers.Main) { task() }
    }

    private suspend fun filters(state: BrowserState): SpaceFilters {
        val opened =
            withTimeout(60_000) { state.filters.first { it != FilterState.Opening } }
        return (opened as FilterState.Open).filters
    }

    private suspend fun waitFor(what: String, limit: Long = 45_000, done: () -> Boolean) {
        withTimeoutOrNull(limit) { while (!done()) delay(20) } ?: fail("No $what. Saw ${site.requests}")
    }

    private suspend fun visit(state: BrowserState, engine: Engine, url: String): MobileTab {
        val visit = withContext(Dispatchers.IO) { state.core.openUrl(state.side.spaceId, url) }
        if (engine != state.platformEngine)
            withContext(Dispatchers.IO) {
                state.core.perform(Action.TAB_ENGINE, visit.id, engine.name)
            }
        state.observe()
        state.select(visit.id)
        state.drain()
        val tab = checkNotNull(state.current)
        assertEquals(engine, tab.engine)
        val driver = if (engine == Engine.Gecko) GeckoPage(tab, app.blocker) else ChromiumPage(tab)
        tab.driver = driver
        frame.addView(driver.attach(frame.context))
        tab.lifecycle(true, true)
        return tab
    }

    private fun exercise(engine: Engine, separate: Boolean) = main {
        if (separate) spaces.open(null, "Field", canCheck(Engine.Chromium))
        val state = spaces.current
        assertEquals(separate, state.separate)
        val rules = filters(state)
        val space = state.side.spaceId
        withContext(Dispatchers.IO) {
            assertTrue(
                rules
                    .saveRules(
                        space,
                        "",
                        "||127.0.0.1^*marker-orchard.js\$script\n127.0.0.1##.sample-ad",
                    )
                    .isEmpty()
            )
        }
        val before = SystemClock.elapsedRealtime()
        val tab = visit(state, engine, site.page())
        waitFor("title") { tab.title.contains("plain.js") || tab.failure != null }
        Log.i("MellowFilters", "$engine first page ${SystemClock.elapsedRealtime() - before} ms")
        assertNull(tab.failure)
        assertEquals(1, site.seen("plain.js"))
        assertEquals("The blocked script reached the server.", 0, site.seen("marker-orchard.js"))
        waitFor("count") { (tab.filter.blocking?.blocked ?: 0) > 0 }
        val seen = checkNotNull(tab.filter.blocking)
        assertTrue(seen.enabled)
        Log.i("MellowFilters", "$engine ${seen.blocked} ${seen.rows}")
        // Gecko asks again for a script that its preload scanner could not get.
        assertTrue(seen.toString(), seen.blocked in 1..2)
        assertEquals(listOf("127.0.0.1" to seen.blocked), seen.rows.map { it.host to it.count })

        // Turn blocking off for this site, without any list or network call.
        state.changeFilters(tab) { setSite(space, tab.url, false, false) }
        state.drain()
        waitFor("script after the switch") { site.seen("marker-orchard.js") > 0 }
        waitFor("state of the switch") { tab.filter.blocking?.enabled == false }
        val count = site.seen("marker-orchard.js")
        state.changeFilters(tab) { setSite(space, tab.url, false, null) }
        state.drain()
        waitFor("blocked script") { tab.filter.blocking?.let { it.enabled && it.blocked > 0 } == true }
        assertEquals(count, site.seen("marker-orchard.js"))
        if (separate) {
            val locked = spaces.current
            spaces.lock(locked)
            assertFalse(tab.alive)
        }
    }

    @Test fun geckoBlocksInAnOrdinarySpace() = exercise(Engine.Gecko, false)

    @Test fun geckoBlocksInAnIsolatedSpace() = exercise(Engine.Gecko, true)

    @Test fun webViewBlocksInAnOrdinarySpace() = exercise(Engine.Chromium, false)

    @Test fun webViewBlocksInAnIsolatedSpace() = exercise(Engine.Chromium, true)

    private suspend fun stopped(engine: Engine) {
        val state = spaces.current
        filters(state)
        val tab = visit(state, engine, site.page())
        waitFor("first page") { tab.title.contains("plain.js") }
        val address = tab.url
        tab.driver!!.go(BAD)
        waitFor("stopped page") { tab.filter.stopped != null || tab.failure != null }
        delay(1500)
        assertEquals(BAD, tab.filter.stopped)
        assertNull(tab.failure)
        assertFalse(tab.loading)
        // The page before it is still there, and its address too.
        assertEquals(address, tab.url)
        // After a confirmation the engine really tries to open it, once.
        tab.filter.openStopped!!.invoke()
        waitFor("attempt") { tab.failure != null || tab.url.startsWith(BAD) }
        assertNull(tab.filter.stopped)
    }

    @Test fun geckoStopsADangerousPage() = main { stopped(Engine.Gecko) }

    @Test fun webViewStopsADangerousPage() = main { stopped(Engine.Chromium) }

    /** A full set of exceptions and rules, as the core allows it. */
    private fun fullSize(engine: Engine) = main {
        val state = spaces.current
        val rules = filters(state)
        val space = state.side.spaceId
        val text =
            buildString {
                append("||127.0.0.1^*marker-orchard.js\$script")
                var n = 0
                while (length < 47_900) append("\n||ads${n++}.long-tracker-name.example^\$third-party")
            }
        withContext(Dispatchers.IO) {
            assertTrue(rules.saveRules(space, "", text).isEmpty())
            for (n in 0 until SITES)
                rules.setSite(space, "https://shop$n.a-realistic-name.co.uk/", true, false)
            rules.setSite(space, site.page(), false, null)
        }
        val overlay = withContext(Dispatchers.IO) { rules.gecko(space).overlay }
        val before = SystemClock.elapsedRealtime()
        val tab = visit(state, engine, site.page())
        waitFor("title") { tab.title.contains("plain.js") || tab.failure != null }
        val first = SystemClock.elapsedRealtime() - before
        assertNull(tab.failure)
        assertEquals(0, site.seen("marker-orchard.js"))
        val changed = SystemClock.elapsedRealtime()
        withContext(Dispatchers.IO) { rules.setSite(space, site.page(), false, false) }
        assertTrue(checkNotNull(tab.filter.renew)())
        val renewed = SystemClock.elapsedRealtime() - changed
        tab.refresh()
        waitFor("script after the switch") { site.seen("marker-orchard.js") > 0 }
        Log.i(
            "MellowFilters",
            "$engine full size: overlay ${overlay.length} bytes, first page $first ms, change $renewed ms",
        )
    }

    @Test fun geckoTakesAFullSizeOverlay() = fullSize(Engine.Gecko)

    @Test fun webViewTakesAFullSizeOverlay() = fullSize(Engine.Chromium)

    @Test
    fun aProtectedSpaceBlocksAndLeavesNothingOnDisk() = main {
        val root = spaces.root
        filters(root)
        val child =
            withContext(Dispatchers.IO) {
                root.core.createNamedProtected(
                    root.core.beginProtected(),
                    "Field",
                    "Long and unique test phrase",
                )
            }
        val state = BrowserState(child, profiles = false)
        root.foreground = true
        assertTrue(spaces.enterProtected(root, state))
        val rules = filters(state)
        val space = state.side.spaceId
        withContext(Dispatchers.IO) {
            rules.saveRules(space, "", "||127.0.0.1^*marker-orchard.js\$script\n||$SECRET.example^")
            rules.setSite(space, "https://$SECRET.test/", false, false)
        }
        val tab = visit(state, Engine.Gecko, site.page())
        assertNotNull(tab.privateContext)
        waitFor("title") { tab.title.contains("plain.js") || tab.failure != null }
        assertNull(tab.failure)
        assertEquals(0, site.seen("marker-orchard.js"))
        waitFor("count") { (tab.filter.blocking?.blocked ?: 0) > 0 }
        delay(3000)
        val open = withContext(Dispatchers.IO) { leaks() }
        spaces.lock(state)
        assertFalse(tab.alive)
        assertEquals(FilterState.Failed, tab.filter.state.value)
        delay(3000)
        val found = withContext(Dispatchers.IO) { leaks() }
        assertEquals("While the Space was open", emptyList<String>(), open)
        assertEquals("After it locked", emptyList<String>(), found)
    }

    /** What the shield prints about an engine has to be true. */
    private fun abilities(engine: Engine) = main {
        val state = spaces.current
        val rules = filters(state)
        val space = state.side.spaceId
        val text =
            """
            127.0.0.1##.sample-ad
            127.0.0.1##.sample-box:has-text(Sponsored)
            127.0.0.1##+js(set, mellowFlag, true)
            ||127.0.0.1^*/replace-me.js${'$'}script,redirect=noop.js
            ||127.0.0.1^*/socket${'$'}websocket
            ||127.0.0.1^*/param${'$'}removeparam=track
            ||127.0.0.1^*/abilities${'$'}csp=img-src 'none'
            """
                .trimIndent()
        val errors = withContext(Dispatchers.IO) { rules.saveRules(space, "", text) }
        assertEquals(errors.toString(), 0, errors.size)
        val tab = visit(state, engine, site.page("abilities"))
        waitFor("result") { site.requests.any { it.startsWith("/result?") } || tab.failure != null }
        assertNull(tab.failure)
        val (early, css, procedural, replaced) =
            site.requests.first { it.startsWith("/result?") }.substringAfter('?').split(',')
        val seen =
            mapOf(
                "scriptlets" to (early == "true"),
                "cosmetic" to (css == "true"),
                "procedural" to (procedural == "true"),
                "redirects" to (replaced == "true" && site.seen("replace-me.js") == 0),
                "websockets" to (site.seen("socket") == 0),
                "removeparam" to (site.seen("param?keep=1") == 1),
                "csp" to (site.seen("csp.png") == 0),
            )
        val told = engine.capabilities()
        val promised =
            mapOf(
                "scriptlets" to told.scriptlets,
                "cosmetic" to told.cosmetic,
                "procedural" to told.procedural,
                "redirects" to told.redirects,
                "websockets" to told.websockets,
                "removeparam" to told.removeparam,
                "csp" to told.csp,
            )
        Log.i("MellowFilters", "$engine abilities $seen")
        assertEquals(promised, seen)
    }

    @Test
    fun theStyleScriptReportsEachNameOnce() = main {
        filters(spaces.current)
        visit(spaces.current, Engine.Chromium, site.page("styles"))
        waitFor("names") { site.requests.any { it.startsWith("/names?") } }
        assertEquals(
            "/names?true,ad-box.late-ad.turned.wide,late.top,none",
            site.requests.first { it.startsWith("/names?") },
        )
    }

    @Test fun geckoDoesWhatTheShieldSays() = abilities(Engine.Gecko)

    @Test fun webViewDoesWhatTheShieldSays() = abilities(Engine.Chromium)

    /** Ordinary Spaces share sign-ins, and so one Gecko context, but not their switch. */
    private fun opposite(engine: Engine) = main {
        val state = spaces.current
        val rules = filters(state)
        val home = state.side.spaceId
        val second = withContext(Dispatchers.IO) { state.core.createSpace("Second") }
        withContext(Dispatchers.IO) {
            rules.saveRules(home, "", "||127.0.0.1^*marker-orchard.js\$script")
            rules.setSpace(second, false)
        }
        val blocked = visit(state, engine, site.page("home"))
        waitFor("home page") { blocked.title.contains("plain.js") }
        assertEquals(0, site.seen("marker-orchard.js"))
        state.observe()
        state.changeSpace(second)
        val free = visit(state, engine, site.page("second"))
        assertEquals(second, free.filter.space)
        waitFor("second page") { site.seen("marker-orchard.js") == 1 }
        waitFor("second title") { free.title.contains("marker-orchard.js") }
        assertEquals(false, free.filter.blocking?.enabled)
        // The first tab is not in front. It still follows its own Space.
        assertEquals(home, blocked.filter.space)
        blocked.driver!!.go(site.page("home-again"))
        waitFor("background page") { site.seen("home-again") == 1 && site.seen("plain.js") == 3 }
        waitFor("background title") { !blocked.loading && blocked.url.endsWith("home-again") }
        delay(500)
        assertEquals(1, site.seen("marker-orchard.js"))
        assertEquals(true, blocked.filter.blocking?.enabled)
        free.driver!!.go(site.page("second-again"))
        waitFor("front page") { site.seen("marker-orchard.js") == 2 }
        // Shown in the other Space, a tab follows that one from its next page on.
        blocked.viewedIn(state.core, second)
        assertTrue(checkNotNull(blocked.filter.renew)())
        blocked.driver!!.go(site.page("moved"))
        waitFor("moved page") { site.seen("marker-orchard.js") == 3 }
    }

    @Test fun geckoSpacesKeepOppositeSwitches() = opposite(Engine.Gecko)

    @Test fun webViewSpacesKeepOppositeSwitches() = opposite(Engine.Chromium)

    @Test
    fun aPageWithoutBlockingIsAlsoWithoutTheSpaceAndEndsAtTheNextOne() = main {
        val state = spaces.current
        filters(state)
        val tab = visit(state, Engine.Gecko, site.page())
        waitFor("first page") { tab.title.contains("plain.js") }
        tab.driver!!.reload()
        waitFor("a sign-in of this Space") { "/page" in site.signedIn }
        val page = UnfilteredPage(site.page("leave"))
        frame.addView(page.createSurface(frame.context))
        waitFor("page without blocking") { site.seen("leave") == 1 || page.ended }
        waitFor("end of the page") { page.ended }
        assertEquals(1, site.seen("leave"))
        assertFalse("It used the sign-in of the Space.", "/leave" in site.signedIn)
        delay(1000)
        assertEquals("The next page opened without blocking.", 0, site.seen("next"))
        page.close()
        // The tab itself still works and still blocks.
        tab.driver!!.reload()
        waitFor("the tab") { site.requests.count { it == "/page" } >= 3 }
        assertNull(tab.failure)
    }

    @Test
    fun aSilentPortCanRecoverWithoutAReconnectFromGecko() = main {
        val state = spaces.current
        val rules = filters(state)
        withContext(Dispatchers.IO) {
            rules.saveRules(state.side.spaceId, "", "||127.0.0.1^*marker-orchard.js\$script")
        }
        val before = visit(state, Engine.Gecko, site.page())
        waitFor("first page") { before.title.contains("plain.js") }

        // Stand in for a silent process that also ignores disconnect.
        var closed = false
        val silent = object : FilterLink {
            override fun send(message: JSONObject) = Unit

            override fun close() {
                closed = true
            }
        }
        app.blocker.port.connect(silent)
        val after = visit(state, Engine.Gecko, site.page("recovered"))
        waitFor("silent port") { closed }
        assertEquals(0, site.seen("recovered"))
        waitFor("reloaded blocker") { after.title.contains("plain.js") || after.failure != null }
        assertNull(after.failure)
        assertEquals(1, site.seen("recovered"))
        assertEquals(0, site.seen("marker-orchard.js"))
        waitFor("count") { (after.filter.blocking?.blocked ?: 0) > 0 }
    }

    /** Target the extension alone. The GPU and page processes share the app's prefix. */
    @Test
    fun aKilledExtensionProcessLetsNothingThrough() = main {
        assumeTrue(withContext(Dispatchers.IO) { shell("su 0 id -u").trim() == "0" })
        val state = spaces.current
        val rules = filters(state)
        withContext(Dispatchers.IO) {
            rules.saveRules(state.side.spaceId, "", "||127.0.0.1^*marker-orchard.js\$script")
        }
        val before = visit(state, Engine.Gecko, site.page())
        waitFor("first page") { before.title.contains("plain.js") }
        // Pages close and open at different moments of the restart.
        for ((round, pause) in listOf(0L, 300L, 700L, 1200L).withIndex()) {
            withContext(Dispatchers.IO) {
                val extensions =
                    shell("su 0 pgrep -f ^app[.]mellownext[.]checks:isolatedTab")
                        .lines()
                        .mapNotNull { it.toIntOrNull() }
                        .filter { it > 1 && hasExtensionThread(it) }
                assertEquals(1, extensions.size)
                shell("su 0 kill -9 ${extensions.single()}")
            }
            waitFor("lost connection") { !app.blocker.port.connected }
            delay(pause)
            state.current?.driver?.close()
            val started = SystemClock.elapsedRealtime()
            val after = visit(state, Engine.Gecko, site.page("after-$round"))
            waitFor("page after restart $round", 60_000) {
                after.title.contains("plain.js") || after.failure != null
            }
            Log.i("MellowFilters", "restart $round: page after ${SystemClock.elapsedRealtime() - started} ms")
            assertNull(after.failure)
            assertEquals(0, site.seen("marker-orchard.js"))
            waitFor("count") { (after.filter.blocking?.blocked ?: 0) > 0 }
        }
    }

    // Android names each isolated service with a random suffix. Gecko
    // names its main thread for the kind of content it runs.
    private fun hasExtensionThread(pid: Int): Boolean {
        val tasks = shell("su 0 ls -1 /proc/$pid/task").lines().mapNotNull { it.toIntOrNull() }
        if (tasks.isEmpty()) return false
        val names = tasks.joinToString(" ") { "/proc/$pid/task/$it/comm" }
        if (shell("su 0 cat $names").lineSequence().any { it == "WebExtensions" }) return true
        // Some builds only use this thread name during startup.
        val startup = shell("logcat -d --pid=$pid -v brief -s WebExtensions")
        return startup.lineSequence().any { it.contains("/WebExtensions(") }
    }

    private fun shell(command: String) =
        ParcelFileDescriptor.AutoCloseInputStream(tools.uiAutomation.executeShellCommand(command))
            .use { it.readBytes().decodeToString() }

    /** Downloads the add-on that earlier versions installed. Skipped without a network. */
    @Test
    fun anInstalledUBlockOriginIsGoneBeforeThePage() = main {
        val controller = app.blocker.runtime.webExtensionController
        suspend fun installed() =
            suspendCancellableCoroutine<Boolean> { done ->
                controller.list().accept(
                    { found -> done.resume(found.orEmpty().any { it.id == FORMER_BLOCKER }) },
                    { done.resume(false) },
                )
            }
        controller.promptDelegate =
            object : WebExtensionController.PromptDelegate {
                override fun onInstallPromptRequest(
                    extension: WebExtension,
                    permissions: Array<out String>,
                    origins: Array<out String>,
                    dataCollectionPermissions: Array<out String>,
                ) =
                    GeckoResult.fromValue(WebExtension.PermissionPromptResponse(true, false, false))
            }
        controller.install(
            "https://addons.mozilla.org/firefox/downloads/file/5456990/ublock_origin-1.78.2.xpi"
        )
        withTimeoutOrNull(40_000) { while (!installed()) delay(200) }
        controller.promptDelegate = null
        assumeTrue(installed())
        // Reuse the runtime's blocker. A second one would receive future
        // connections after a crash while the app still waits on the first.
        app.blocker.start()
        withTimeoutOrNull(20_000) { while (installed()) delay(100) }
        assertFalse(installed())
    }

    /** Every file of this app, including the profile of Gecko and the lists. */
    private fun leaks(): List<String> {
        val marks = listOf(SECRET.toByteArray(), SECRET.toByteArray(Charsets.UTF_16LE))
        val root = checkNotNull(app.dataDir)
        return root
            .walkTopDown()
            .filter { it.isFile && it.length() < 64L shl 20 && "/lib/" !in it.path }
            .filter { file ->
                val bytes = runCatching { file.readBytes() }.getOrNull() ?: return@filter false
                marks.any { bytes.contains(it) }
            }
            .map { it.relativeTo(root).path }
            .toList()
    }

    private fun ByteArray.contains(part: ByteArray): Boolean {
        outer@ for (i in 0..size - part.size) {
            if (this[i] != part[0]) continue
            for (j in 1 until part.size) if (this[i + j] != part[j]) continue@outer
            return true
        }
        return false
    }

    private companion object {
        const val SITES = 1998
        const val SECRET = "marker-lighthouse"
        const val BAD = "https://7zip.fr/"
    }
}
