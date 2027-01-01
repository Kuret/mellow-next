package app.mellownext.lab

import android.accessibilityservice.AccessibilityService
import android.app.Activity
import android.app.UiAutomation
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Rect
import android.net.Uri
import android.os.Build
import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
import android.view.SurfaceView
import android.view.TextureView
import android.view.View
import android.view.ViewGroup
import android.view.Window
import android.view.WindowInsets
import android.view.WindowManager
import androidx.compose.runtime.MutableState
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import app.mellownext.core.Action
import java.io.File
import java.net.InetAddress
import java.net.ServerSocket
import kotlin.concurrent.thread
import kotlin.math.abs
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith

/**
 * The browser around a GeckoView page that draws straight to the screen. Every page is one flat
 * color with a marker in each corner, so a surface that is blank, stale, stretched or out of place
 * shows in the pixels of a screenshot. Run with the argument `fasterGecko=false` to check the other
 * surface.
 */
@RunWith(AndroidJUnit4::class)
class GeckoSurfaceInstrumentedTest {
    private val tools = InstrumentationRegistry.getInstrumentation()
    private val device: UiAutomation = tools.uiAutomation
    private val app = tools.targetContext.applicationContext as LabApplication
    private val faster = InstrumentationRegistry.getArguments().getString("fasterGecko") != "false"
    private val pages = Pages()
    private lateinit var scenario: ActivityScenario<BrowserActivity>
    private lateinit var state: BrowserState
    private val density
        get() = tools.targetContext.resources.displayMetrics.density

    private class Pages : AutoCloseable {
        private val socket = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))

        init {
            thread(isDaemon = true) {
                while (!socket.isClosed) {
                    val client = runCatching { socket.accept() }.getOrNull() ?: break
                    thread(isDaemon = true) {
                        runCatching {
                            client.use {
                                val path = it.getInputStream().bufferedReader().readLine()
                                val body = page(path.split(' ')[1].removePrefix("/")).toByteArray()
                                val head =
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n" +
                                        "Content-Length: ${body.size}\r\nConnection: close\r\n\r\n"
                                it.getOutputStream().write(head.toByteArray() + body)
                            }
                        }
                    }
                }
            }
        }

        fun url(name: String) = "http://127.0.0.1:${socket.localPort}/$name"

        private fun page(name: String): String {
            val color = colors[name.substringBefore('-')] ?: Color.WHITE
            val extra =
                when (name.substringAfter('-', "")) {
                    "form" -> "<input style='position:fixed;top:45%;left:20%;width:60%;height:60px'>"
                    "video" -> VIDEO
                    else -> ""
                }
            return """<!doctype html><meta name=viewport content="width=device-width,interactive-widget=resizes-content">
                <title>$name</title><style>
                html{background:${css(color)}} body{margin:0;height:300vh}
                i{position:fixed;width:48px;height:48px}</style>
                <i style="top:0;left:0;background:${css(MARKERS[0])}"></i>
                <i style="top:0;right:0;background:${css(MARKERS[1])}"></i>
                <i style="bottom:0;left:0;background:${css(MARKERS[2])}"></i>
                <i style="bottom:0;right:0;background:${css(MARKERS[3])}"></i>$extra"""
        }

        private fun css(color: Int) = "#%06x".format(color and 0xffffff)

        override fun close() = socket.close()
    }

    @Before
    fun openBrowser() {
        shell("settings put secure immersive_mode_confirmations confirmed")
        app.profiles.fasterGecko = faster
        scenario = ActivityScenario.launch(BrowserActivity::class.java)
        until("the browser opens") { it.owner.partitions != null && !it.owner.busy }
        onBrowser {
            it.owner.welcome = false
            state = requireNotNull(it.owner.partitions).root
            state.preferences { prefs -> prefs.copy(appearance = "System") }
            state.action(Action.GLOBAL_ENGINE, "", "Gecko")
        }
        until("Gecko is the default") { state.side.globalEngine == "Gecko" }
    }

    @After
    fun closeBrowser() {
        shell("wm size reset")
        shell("wm density reset")
        device.setRotation(UiAutomation.ROTATION_UNFREEZE)
        scenario.close()
        pages.close()
    }

    @Test
    fun theSidebarSlidesOverThePage() {
        open("green")
        val screen = screen()
        val y = screen.height * .3f
        drag(2f, screen.height * .5f, screen.width * .7f, screen.height * .5f) {
            val half = shot("sidebar-half")
            assertFalse("The page covers the sidebar.", near(half, 40f, y, GREEN))
            assertTrue("The page is gone.", greenish(half, screen.width * .96f, y))
        }
        until("the sidebar opens") { state.revealing }
        settle()
        val open = shot("sidebar-open")
        assertFalse(near(open, screen.width * .4f, y, GREEN))
        assertTrue(greenish(open, screen.width * .97f, y))
        tap(screen.width * .97f, y)
        until("the sidebar closes") { !state.revealing }
        whole("sidebar-closed", GREEN)
    }

    @Test
    fun spacesSwipeOverThePage() {
        open("green")
        val home = state.side.spaceId
        onBrowser { state.createSpace("Second") }
        until("the Space opens") { state.side.spaceId != home }
        val second = state.side.spaceId
        open("violet")
        onBrowser { state.revealing = true }
        settle()
        val screen = screen()
        val y = screen.height * .6f
        drag(screen.width * .15f, y, screen.width * .75f, y) {
            val half = shot("space-half")
            assertFalse(near(half, screen.width * .4f, y, VIOLET))
            assertFalse(near(half, screen.width * .4f, y, GREEN))
        }
        until("the first Space comes back") { state.side.spaceId == home }
        settle()
        shot("space-first")
        onBrowser { state.revealing = false }
        whole("space-page", GREEN)
        onBrowser { state.changeSpace(second) }
        whole("space-second-page", VIOLET)
    }

    @Test
    fun aSplitFollowsItsDivider() {
        fold(open = true)
        val first = open("green")
        val second = open("violet")
        onBrowser {
            state.select(first)
            state.split(first, second)
        }
        until("the split opens") { state.panes.size == 2 && state.wide }
        whole("split-unfolded", GREEN, VIOLET, rounded = true)
        // Injected touches miss their target while the size is overridden.
        fold(open = false)
        device.setRotation(UiAutomation.ROTATION_FREEZE_90)
        settle()
        whole("split", GREEN, VIOLET, rounded = true)
        val before = bounds().first()
        val x = before.right + 4 * density
        drag(x, before.exactCenterY(), x + before.width() * .4f, before.exactCenterY()) {
            settle()
            whole("split-dragging", GREEN, VIOLET, rounded = true)
        }
        settle()
        whole("split-moved", GREEN, VIOLET, rounded = true)
        assertTrue(bounds().first().width() > before.width() * 1.25)
    }

    @Test
    fun aPageFollowsTheSizeOfTheScreen() {
        open("green")
        whole("size-folded", GREEN)
        fold(open = true)
        whole("size-unfolded", GREEN, rounded = true)
        device.setRotation(UiAutomation.ROTATION_FREEZE_90)
        SystemClock.sleep(1000)
        whole("size-unfolded-turned", GREEN, rounded = null)
        fold(open = false)
        whole("size-folded-turned", GREEN, rounded = null)
        device.setRotation(UiAutomation.ROTATION_FREEZE_0)
        whole("size-back", GREEN)
    }

    @Test
    fun aVideoFillsTheScreen() {
        open("green-video")
        val page = bounds().single()
        poll("The video on the page") {
            near(screen(), page.exactCenterX(), page.top + page.height() * .45f, ORANGE)
        }
        tap(page.exactCenterX(), page.top + page.height() * .45f)
        until("the video fills the screen") { state.fullscreen != null }
        poll("Full-screen video") {
            val image = shot("video")
            val edges = listOf(.1f to .5f, .9f to .5f, .5f to .1f, .5f to .9f)
            edges.none { (x, y) -> near(image, image.width * x, image.height * y, GREEN) } &&
                near(image, image.width * .25f, image.height * .5f, ORANGE)
        }
        onBrowser { state.current?.exitFullscreen() }
        whole("video-left", GREEN, center = false)
    }

    @Test
    fun theKeyboardShrinksThePage() {
        shell("settings put secure show_ime_with_hard_keyboard 1")
        open("green-form")
        val before = bounds().single()
        tap(before.exactCenterX(), before.top + before.height() * .45f + 30 * density)
        until("the keyboard opens") {
            it.window.decorView.rootWindowInsets.isVisible(WindowInsets.Type.ime())
        }
        SystemClock.sleep(1000)
        whole("keyboard", GREEN, center = false)
        assertTrue(bounds().single().height() < before.height() * .8)
        device.performGlobalAction(AccessibilityService.GLOBAL_ACTION_BACK)
        until("the keyboard closes") {
            !it.window.decorView.rootWindowInsets.isVisible(WindowInsets.Type.ime())
        }
        whole("keyboard-closed", GREEN, center = false)
    }

    @Test
    fun aPageComesBackAfterEachTabSwitch() {
        val first = open("green")
        val second = open("violet")
        onBrowser { state.preferences { it.copy(appearance = "Graphite") } }
        settle()
        repeat(5) {
            switch(first)
            whole("switch-first", GREEN)
            switch(second)
            whole("switch-second", VIOLET)
        }
        onBrowser { state.show(Card.Settings) }
        settle()
        val sheet = shot("switch-sheet")
        assertFalse(near(sheet, sheet.width * .5f, sheet.height * .7f, VIOLET))
        onBrowser { state.dismiss() }
        whole("switch-sheet-closed", VIOLET)
    }

    @Test
    fun theSettingAppliesToNewTabs() {
        val first = open("green")
        val old = surface(0)
        app.profiles.fasterGecko = !faster
        try {
            onBrowser { state.open(pages.url("violet")) }
            until("the new tab loads") { state.current?.title == "violet" }
            whole("setting-new", VIOLET)
            if (Build.VERSION.SDK_INT >= 31) assertNotEquals(faster, surface(0) is SurfaceView)
            onBrowser { state.select(first) }
            whole("setting-old", GREEN)
            assertEquals(old.javaClass, surface(0).javaClass)
        } finally {
            app.profiles.fasterGecko = faster
        }
    }

    @Test
    fun thePageStaysOutOfRecents() {
        open("green")
        // Android 13 and later never take a picture. Without that, as on
        // Android 12, the secure window has to keep the page out.
        for (picture in listOf(false, true)) {
            if (picture && Build.VERSION.SDK_INT >= 33)
                onBrowser { it.setRecentsScreenshotEnabled(true) }
            val name = if (picture) "recents-secure" else "recents"
            // From the page itself, Recents first shows the live window. The
            // stored picture only appears after leaving it.
            device.performGlobalAction(AccessibilityService.GLOBAL_ACTION_HOME)
            SystemClock.sleep(1500)
            device.performGlobalAction(AccessibilityService.GLOBAL_ACTION_RECENTS)
            SystemClock.sleep(2500)
            assertEquals("The page is in Recents.", 0, count(shot(name), GREEN))
            device.performGlobalAction(AccessibilityService.GLOBAL_ACTION_HOME)
            SystemClock.sleep(1500)
            tools.targetContext.startActivity(
                Intent(tools.targetContext, BrowserActivity::class.java)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            )
            until("the browser returns") { it.awake }
            whole("$name-returned", GREEN)
        }
        onBrowser { it.window.addFlags(WindowManager.LayoutParams.FLAG_SECURE) }
        SystemClock.sleep(1000)
        assertEquals("A secure window shows its page.", 0, count(shot("secure"), GREEN))
        onBrowser { it.window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE) }
        whole("secure-cleared", GREEN)
    }

    @Test
    fun aProtectedSpaceKeepsItsSurface() {
        val id = open("green")
        val space = state.side.spaceId
        // The password prompt covers the page that was open.
        onBrowser { assertTrue(it.access.request(null, title = "Private")) }
        SystemClock.sleep(1500)
        assertEquals(0, count(shot("protected-prompt"), GREEN))
        onBrowser { it.access.cancel() }
        whole("protected-cancelled", GREEN)

        val root = state
        val child = runBlocking {
            root.core.createNamedProtected(root.core.beginProtected(), "Private", PHRASE)
        }
        onBrowser {
            it.secureDisplay()
            val next = BrowserState(child, profiles = false)
            assertTrue(requireNotNull(it.owner.partitions).enterProtected(root, next))
            state = next
        }
        open("violet")
        assertFalse(surface(0) is SurfaceView)
        poll("The protected page") { drawn(surface(0) as TextureView, VIOLET) }
        val image = shot("protected")
        assertEquals(0, count(image, VIOLET))
        assertEquals(0, count(image, GREEN))
        onBrowser { requireNotNull(it.owner.partitions).lock(state) }
        state = root
        until("the lock clears the secure window") {
            it.window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE == 0
        }
        whole("protected-locked", GREEN)

        onBrowser { state.hideSession() }
        until("the session hides") { state.side.locked }
        settle()
        assertEquals(0, count(shot("session-hidden"), GREEN))
        onBrowser { state.unlock() }
        until("the session returns") { !state.side.locked }
        onBrowser {
            state.changeSpace(space)
            state.select(id)
        }
        whole("session-shown", GREEN)
    }

    @Test
    fun comparePixelsReadsTheGeckoPane() {
        val id = open("green")
        // The menu only offers this with a recent WebView. The Gecko pane needs none.
        val comparing = BrowserState::class.java.getDeclaredField("comparing\$delegate")
        comparing.isAccessible = true
        onBrowser {
            val row = requireNotNull(state.side.item(id))
            @Suppress("UNCHECKED_CAST")
            (comparing.get(state) as MutableState<MobileComparison?>).value =
                MobileComparison(
                    row,
                    Engine.Gecko,
                    requireNotNull(state.sites),
                    filter = { PageFilter(state.filters) },
                )
        }
        until("the Gecko pane loads") { state.comparing?.pages?.last()?.activeOrigin != null }
        poll("The Gecko pane") { drawn(surfaces().single() as TextureView, GREEN) }
        settle()
        shot("comparison")
        var region: Rect? = null
        lateinit var window: Window
        until("the pane can be read") { activity ->
            window = activity.window
            region = geckos(activity).single().paneBounds(window)
            region != null
        }
        val copy = runBlocking {
            withContext(Dispatchers.Main) {
                // The other pane can be empty here. Read this one in two halves.
                capturePanes(window, {
                    region?.let {
                        val half = it.width() / 2
                        listOf(
                            Rect(it.left, it.top, it.left + half, it.bottom),
                            Rect(it.left + half, it.top, it.left + 2 * half, it.bottom),
                        )
                    }
                })
            }
        }
        val frames = requireNotNull(copy)
        save("comparison-pixels", frames.first())
        frames.forEachIndexed { side, frame ->
            val edge = if (side == 0) 0f else frame.width - 60f
            assertTrue(near(frame, edge + 30, 30f, MARKERS[side]))
            assertTrue(near(frame, frame.width * .5f, frame.height * .5f, GREEN))
        }
        onBrowser { state.leaveComparison(discard = true) }
        whole("comparison-left", GREEN)
    }

    @Test
    fun previewKeepsItsSurface() {
        val link =
            Intent(tools.targetContext, PreviewActivity::class.java)
                .setAction(Intent.ACTION_VIEW)
                .setData(Uri.parse(pages.url("violet")))
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        // Preview forgets its intent, so ActivityScenario would never find it.
        val preview = tools.startActivitySync(link) as PreviewActivity
        try {
            lateinit var view: View
            poll("The Preview page") {
                tools.runOnMainSync {
                    view = geckos(preview).singleOrNull()?.let(::drawing) ?: preview.window.decorView
                }
                assertFalse(view is SurfaceView)
                (view as? TextureView)?.let { drawn(it, VIOLET) } == true
            }
            assertEquals(0, count(shot("preview"), VIOLET))
        } finally {
            tools.runOnMainSync { preview.finish() }
        }
    }

    private fun open(name: String): String {
        val url = pages.url(name)
        onBrowser { state.open(url) }
        until("$name loads") {
            val page = state.current
            page?.failure?.let { failure -> throw AssertionError(failure) }
            page?.url == url && page.activeOrigin != null
        }
        if (Build.VERSION.SDK_INT >= 31 && state.partition == null && !state.protectedSpace)
            assertEquals(faster, surface(surfaces().lastIndex) is SurfaceView)
        return state.selected
    }

    /** No white frame between two pages in a dark theme. */
    private fun switch(id: String) {
        onBrowser { state.select(id) }
        val end = SystemClock.uptimeMillis() + 400
        while (SystemClock.uptimeMillis() < end) {
            val image = device.takeScreenshot()
            val flash = near(image, image.width * .5f, image.height * .3f, Color.WHITE)
            if (flash) save("switch-flash", image)
            assertFalse("The screen flashes.", flash)
        }
    }

    private fun fold(open: Boolean) {
        shell("wm size " + if (open) "2208x1840" else "1080x2400")
        SystemClock.sleep(1500)
    }

    /** Each pane shows its whole page, upright and in the place where the window expects it. */
    private fun whole(
        name: String,
        vararg colors: Int,
        rounded: Boolean? = false,
        center: Boolean = true,
    ) {
        var problem = ""
        poll({ "$name: $problem" }) {
            val panes = bounds().sortedBy { it.left }
            val image = shot(name)
            problem = "${panes.size} panes"
            panes.size == colors.size &&
                panes.zip(colors.toList()).all { (pane, color) ->
                    val inset = 30 * density
                    val spots =
                        listOf(
                            Triple(pane.left + inset, pane.top + inset, MARKERS[0]),
                            Triple(pane.right - inset, pane.top + inset, MARKERS[1]),
                            Triple(pane.left + inset, pane.bottom - inset, MARKERS[2]),
                            Triple(pane.right - inset, pane.bottom - inset, MARKERS[3]),
                            Triple(pane.exactCenterX(), pane.top + pane.height() * .2f, color),
                        )
                    val wrong =
                        spots.filterIndexed { index, (x, y, expected) ->
                            (center || index < 4) && !near(image, x, y, expected)
                        }
                    problem = wrong.joinToString { (x, y, expected) ->
                        "at $x, $y expected %08x but saw %08x"
                            .format(expected, image.getPixel(x.toInt(), y.toInt()))
                    }
                    val cut = !near(image, pane.left + 2f, pane.top + 2f, MARKERS[0])
                    if (rounded != null && cut != rounded) problem += " rounded corner $cut"
                    wrong.isEmpty() && (rounded == null || cut == rounded)
                }
        }
    }

    private fun drawn(view: TextureView, color: Int): Boolean {
        var image: Bitmap? = null
        tools.runOnMainSync { image = view.bitmap }
        return image?.let { near(it, it.width * .5f, it.height * .2f, color) } == true
    }

    private fun geckos(activity: Activity) =
        leaves(activity.window.decorView).filterIsInstance<GeckoSurface>()

    private fun leaves(view: View): List<View> =
        listOf(view) +
            if (view is ViewGroup) (0 until view.childCount).flatMap { leaves(view.getChildAt(it)) }
            else emptyList()

    private fun drawing(page: GeckoSurface) =
        leaves(page).firstOrNull { it is SurfaceView || it is TextureView }

    private fun surfaces(): List<View> {
        val found = mutableListOf<View>()
        onBrowser { activity ->
            geckos(activity).mapNotNullTo(found, ::drawing)
        }
        return found
    }

    private fun surface(index: Int) = surfaces()[index]

    private fun bounds(): List<Rect> {
        val found = mutableListOf<Rect>()
        onBrowser { activity ->
            geckos(activity).forEach { page ->
                val at = IntArray(2)
                page.getLocationOnScreen(at)
                found += Rect(at[0], at[1], at[0] + page.width, at[1] + page.height)
            }
        }
        return found
    }

    private fun onBrowser(block: (BrowserActivity) -> Unit) {
        var failure: Throwable? = null
        scenario.onActivity { activity ->
            try {
                block(activity)
            } catch (problem: Throwable) {
                failure = problem
            }
        }
        failure?.let { throw it }
    }

    private fun until(what: String, test: (BrowserActivity) -> Boolean) =
        poll(what, 60_000) {
            var done = false
            onBrowser { done = test(it) }
            done
        }

    private fun poll(what: String, limit: Long = 20_000, test: () -> Boolean) =
        poll({ what }, limit, test)

    private fun poll(what: () -> String, limit: Long = 20_000, test: () -> Boolean) {
        val end = SystemClock.uptimeMillis() + limit
        while (!test()) {
            if (SystemClock.uptimeMillis() > end) throw AssertionError("Waited for ${what()}")
            SystemClock.sleep(150)
        }
    }

    private fun settle() = SystemClock.sleep(900)

    private fun screen() = device.takeScreenshot()

    private fun shot(name: String) = device.takeScreenshot().also { save(name, it) }

    private fun save(name: String, image: Bitmap) {
        val folder =
            InstrumentationRegistry.getArguments().getString("additionalTestOutputDir")?.let(::File)
                ?: File(tools.targetContext.cacheDir, "screens")
        folder.mkdirs()
        val kind = if (faster) "surface" else "texture"
        File(folder, "$kind-$name.png").outputStream().use {
            image.compress(Bitmap.CompressFormat.PNG, 100, it)
        }
    }

    private fun shell(command: String) {
        device.executeShellCommand(command).use { output ->
            android.os.ParcelFileDescriptor.AutoCloseInputStream(output).readBytes()
        }
    }

    private fun tap(x: Float, y: Float) {
        val down = SystemClock.uptimeMillis()
        touch(down, MotionEvent.ACTION_DOWN, x, y)
        SystemClock.sleep(60)
        touch(down, MotionEvent.ACTION_UP, x, y)
    }

    private fun drag(x: Float, y: Float, toX: Float, toY: Float, during: () -> Unit) {
        val down = SystemClock.uptimeMillis()
        touch(down, MotionEvent.ACTION_DOWN, x, y)
        try {
            for (step in 1..20) {
                SystemClock.sleep(16)
                touch(
                    down,
                    MotionEvent.ACTION_MOVE,
                    x + (toX - x) * step / 20,
                    y + (toY - y) * step / 20,
                )
            }
            SystemClock.sleep(300)
            during()
        } finally {
            touch(down, MotionEvent.ACTION_UP, toX, toY)
        }
    }

    private fun touch(down: Long, action: Int, x: Float, y: Float) {
        val event = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, x, y, 0)
        event.source = InputDevice.SOURCE_TOUCHSCREEN
        assertTrue(device.injectInputEvent(event, true))
        event.recycle()
    }

    private fun near(image: Bitmap, x: Float, y: Float, color: Int): Boolean {
        val at =
            image.getPixel(x.toInt().coerceIn(0, image.width - 1), y.toInt().coerceIn(0, image.height - 1))
        return abs(Color.red(at) - Color.red(color)) < 14 &&
            abs(Color.green(at) - Color.green(color)) < 14 &&
            abs(Color.blue(at) - Color.blue(color)) < 14
    }

    // The page behind the sidebar is dimmed.
    private fun greenish(image: Bitmap, x: Float, y: Float): Boolean {
        val at = image.getPixel(x.toInt(), y.toInt())
        return Color.green(at) > Color.red(at) + 40 && Color.green(at) > Color.blue(at) + 40
    }

    private fun count(image: Bitmap, color: Int): Int {
        var found = 0
        for (y in 0 until image.height step 8) for (x in 0 until image.width step 8) {
            if (near(image, x.toFloat(), y.toFloat(), color)) found++
        }
        return found
    }

    private companion object {
        const val PHRASE = "the meadows above a still lake"
        val GREEN = Color.rgb(0, 160, 64)
        val VIOLET = Color.rgb(160, 0, 200)
        val ORANGE = Color.rgb(240, 140, 0)
        val MARKERS =
            listOf(
                Color.rgb(220, 0, 0),
                Color.rgb(0, 0, 220),
                Color.rgb(230, 230, 0),
                Color.rgb(0, 210, 230),
            )
        val colors = mapOf("green" to GREEN, "violet" to VIOLET)
        const val VIDEO =
            """<video muted playsinline style="position:fixed;left:25%;top:40%;width:50%;background:#000"></video>
            <script>const c=document.createElement('canvas');c.width=320;c.height=180;
            const x=c.getContext('2d');setInterval(()=>{x.fillStyle='rgb(240,140,0)';x.fillRect(0,0,320,180)},50);
            const v=document.querySelector('video');v.srcObject=c.captureStream();v.play();
            document.onclick=()=>v.requestFullscreen()</script>"""
    }
}
