package app.mellownext.lab

import android.content.Context
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.View.MeasureSpec
import app.mellownext.core.*
import java.util.UUID
import kotlin.math.abs
import kotlin.math.roundToInt
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.mozilla.geckoview.GeckoView
import org.robolectric.annotation.Config

@RunWith(BrowserTestRunner::class)
@Config(application = StorageTestApplication::class, sdk = [35])
class MobileComparisonTest {
    @get:Rule val folder = TemporaryFolder()

    class Receiver : ComparisonOutput {
        val actions = mutableListOf<ComparisonAction>()
        val typed = mutableListOf<Int>()
        val queries = mutableListOf<JSONObject>()
        var cancelCount = 0
        override var hasKeyFocus = false

        override fun takeKeyFocus() {
            hasKeyFocus = true
        }

        override fun deliver(step: ComparisonStep): Boolean {
            actions += step.action
            return true
        }

        override fun type(event: KeyEvent): Boolean {
            if (event.action == KeyEvent.ACTION_DOWN) typed += event.keyCode
            return true
        }

        /** Every look at the page shows one more key. */
        var beat = 0

        override fun cancel() {
            cancelCount++
        }
    }

    @Test
    fun checkedEventsReachBothNativeChildrenAtTheirOwnScale() = exercise { pair ->
        with(SwipeViews(pair)) {
            touch(MotionEvent.ACTION_DOWN, 50f, 44f, i = 0)
            touch(MotionEvent.ACTION_DOWN, 100f, 44f)
            pair.chooseLeader(0)
            assertEquals(1, pair.leader)
            touch(MotionEvent.ACTION_UP, 100f, 44f)
            assertTrue(native.all { it.touches.isEmpty() })
            pair.settle()
            native.forEachIndexed { i, child ->
                assertEquals(
                    listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP),
                    child.touches.map { it.first },
                )
                assertEquals((i + 1) * 50f, child.touches.first().second, .01f)
            }
            pair.gesture(1, ComparisonAction.WHEEL, 0.2, 0.6, 0, -120)
            pair.settle()
            assertTrue(native.all { MotionEvent.ACTION_SCROLL in it.generic })
            views[1].dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_CTRL_LEFT))
            views[1].dispatchKeyEvent(key(KeyEvent.KEYCODE_1))
            assertEquals(0, pair.leader)
            views[0].dispatchKeyEvent(key(KeyEvent.KEYCODE_2))
            assertEquals(1, pair.leader)
            assertNull(pair.reason)
            assertTrue(native.all { it.keys.isEmpty() })
            views[1].dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_RIGHT))
            pair.settle()
            assertTrue(native.all { KeyEvent.KEYCODE_DPAD_RIGHT in it.keys })

            // A mouse press has no swipe to wait for.
            val mouse = MotionEvent.obtain(1L, 5L, MotionEvent.ACTION_DOWN, 100f, 44f, 0)
            mouse.source = android.view.InputDevice.SOURCE_MOUSE
            views[1].dispatchTouchEvent(mouse)
            mouse.recycle()
            pair.settle()
            pair.chooseLeader(0)
            assertEquals(1, pair.leader)
            touch(MotionEvent.ACTION_CANCEL, 100f, 44f)
            assertTrue(native.all { it.touches.last().first == MotionEvent.ACTION_CANCEL })
            assertNull(pair.reason)

            pair.useSeparately()
            val before = native.map { it.touches.size }
            touch(MotionEvent.ACTION_DOWN, 100f, 44f)
            touch(MotionEvent.ACTION_UP, 100f, 44f)
            assertEquals(before[1] + 2, native[1].touches.size)
            assertEquals(before[0], native[0].touches.size)
            close()
            assertTrue(native.all { it.released })
        }
    }

    @Test
    fun typedKeysReachTheSameFieldInBothPanesButAPasswordStays() = exercise { pair ->
        with(SwipeViews(pair)) {
            fun press(code: Int) {
                views[1].dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, code))
                views[1].dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, code))
            }
            press(KeyEvent.KEYCODE_A)
            assertTrue(native.all { it.keys.isEmpty() })
            pair.settle()
            val once = listOf(KeyEvent.KEYCODE_A, KeyEvent.KEYCODE_A)
            assertEquals(once, native[1].keys)
            assertEquals(once, native[0].keys)
            assertFalse(pair.keptPrivate)
            press(KeyEvent.KEYCODE_B)
            pair.settle(flags = 1)
            assertTrue(KeyEvent.KEYCODE_B in native[1].keys)
            assertFalse(KeyEvent.KEYCODE_B in native[0].keys)
            assertTrue(pair.keptPrivate)
            assertNull(pair.reason)
            // No question ever names the key or its text.
            assertTrue(receivers.all { it.queries.isEmpty() })

            // The on-screen keyboard writes into one page. Its Enter must not
            // submit an empty field in the other.
            val now = 5L
            val soft =
                KeyEvent(
                    now,
                    now,
                    KeyEvent.ACTION_DOWN,
                    KeyEvent.KEYCODE_ENTER,
                    0,
                    0,
                    android.view.KeyCharacterMap.VIRTUAL_KEYBOARD,
                    0,
                    KeyEvent.FLAG_SOFT_KEYBOARD,
                )
            assertTrue(views[1].dispatchKeyEvent(soft))
            assertTrue(receivers.all { it.queries.isEmpty() })
            assertTrue(KeyEvent.KEYCODE_ENTER in native[1].keys)
            assertFalse(KeyEvent.KEYCODE_ENTER in native[0].keys)
            // Closing is for the browser, not for the page.
            assertFalse(views[1].dispatchKeyEvent(key(KeyEvent.KEYCODE_W)))
            close()
        }
    }

    @Test
    fun aSignInFormPausesBeforeEitherPaneGetsTheClick() = exercise { pair ->
        pair.gesture(1, ComparisonAction.PRESS)
        pair.reply(1, flags = 2)
        assertEquals(ComparisonPause.SENSITIVE, pair.reason)
        assertFalse(pair.separate)
        assertTrue(receivers.all { it.actions.isEmpty() && it.queries.isEmpty() })
        pair.link(1)
        assertNull(pair.reason)
    }

    @Test
    fun aPaneLeftBehindIsSentToTheSameAddressOnce() = exercise { pair ->
        val native = List(2) { TestComparisonEngine() }
        pair.pages.forEachIndexed { i, page -> page.driver = native[i] }
        fun arrive(i: Int, url: String, get: Boolean = true) {
            pair.pages[i].started()
            pair.pages[i].committed(url, get)
            pair.pages[i].finished(true)
        }
        arrive(1, "https://example.test/next")
        assertNull(pair.reason)
        assertEquals(ComparisonStanding.WAITING, pair.standings[0])
        pair.wait { native[0].loads.isNotEmpty() }
        assertEquals(listOf("https://example.test/next"), native[0].loads)
        arrive(0, "https://example.test/next")
        assertEquals(ComparisonStanding.FOLLOWING, pair.standings[0])
        pair.wait { !pair.ticking }
        assertTrue(native[1].loads.isEmpty())
        // The result of a form can't be opened again elsewhere.
        arrive(1, "https://example.test/receipt", get = false)
        pair.wait { !pair.ticking }
        assertEquals(1, native[0].loads.size)
        assertEquals(ComparisonStanding.ELSEWHERE, pair.standings[0])
        // Gecko learns later that it was a plain page after all.
        pair.pages[1].committed("https://example.test/receipt", true)
        pair.wait { native[0].loads.size > 1 }
        assertEquals("https://example.test/receipt", native[0].loads.last())
        assertNull(pair.reason)
    }

    @Test
    fun aNewDocumentAtTheSameAddressIsAnotherDocument() = exercise { pair ->
        val native = List(2) { TestComparisonEngine() }
        pair.pages.forEachIndexed { i, page -> page.driver = native[i] }
        pair.gesture(1, ComparisonAction.PRESS)
        pair.gesture(1, ComparisonAction.RELEASE)
        pair.settle()
        // The leading page posts to its own address. WebView reports the
        // commit before it says that a page started.
        receivers.forEach { it.actions.clear() }
        pair.pages[1].committed("https://example.test/", false)
        pair.pages[1].started()
        pair.pages[1].committed("https://example.test/", false)
        pair.pages[1].finished(true)
        pair.gesture(1, ComparisonAction.PRESS)
        pair.gesture(1, ComparisonAction.RELEASE)
        repeat(20) {
            pair.settle()
            Thread.sleep(16)
            now += 16
            pair.tick()
        }
        assertEquals(2, receivers[1].actions.size)
        assertTrue(receivers[0].actions.isEmpty())
        // Once the other pane is there too, it gets the same click.
        pair.pages[0].started()
        pair.pages[0].committed("https://example.test/", false)
        pair.pages[0].finished(true)
        pair.wait { receivers[0].actions.isNotEmpty() }
        assertEquals(receivers[1].actions, receivers[0].actions)
    }

    @Test
    fun aClickForAPageThatIsLeavingIsHeldBack() = exercise { pair ->
        pair.gesture(1, ComparisonAction.PRESS)
        pair.gesture(1, ComparisonAction.RELEASE)
        pair.reply(1)
        pair.reply(0)
        pair.look(0)
        // The other pane has answered, and starts to load something else.
        pair.pages[0].comparison!!.leave()
        pair.reply(0)
        assertTrue(receivers[0].actions.isEmpty())
        assertEquals(ComparisonStanding.LEFT_OUT, pair.standings[0])
        assertEquals(ComparisonPause.PAGE, pair.leftOut)
        assertNull(pair.reason)
        // It gets nothing more, until the user links the panes again.
        pair.pages[0].finished(true)
        fun tap() {
            pair.gesture(1, ComparisonAction.PRESS)
            pair.gesture(1, ComparisonAction.RELEASE)
            pair.settle()
        }
        tap()
        assertEquals(4, receivers[1].actions.size)
        assertTrue(receivers[0].actions.isEmpty())
        pair.mirror()
        assertFalse(pair.confirming)
        assertNull(pair.leftOut)
    }

    @Test
    fun nothingButMovementReachesTheOtherPaneUntilTheUserConfirmsIt() =
        exercise(mirror = false) { pair ->
            with(SwipeViews(pair)) {
                fun everything() {
                    touch(MotionEvent.ACTION_DOWN, 100f, 44f)
                    touch(MotionEvent.ACTION_UP, 100f, 44f)
                    pair.settle()
                    for (code in listOf(KeyEvent.KEYCODE_A, KeyEvent.KEYCODE_ENTER)) {
                        views[1].dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, code))
                        views[1].dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, code))
                        pair.settle()
                    }
                    pair.beginSwipe(1, .5, .8, .5, .6, false)
                    pair.settle()
                    pair.gesture(1, ComparisonAction.MOVE, .5, .4)
                    pair.gesture(1, ComparisonAction.RELEASE, .5, .4)
                    pair.settle()
                    pair.gesture(1, ComparisonAction.WHEEL, .2, .6, 0, 90)
                    pair.settle()
                    pair.wait { !pair.ticking }
                }
                everything()
                assertTrue(native[1].touches.size >= 4 && native[1].keys.isNotEmpty())
                assertTrue(native[0].touches.isEmpty() && native[0].keys.isEmpty())
                assertTrue(MotionEvent.ACTION_SCROLL in native[0].generic)
                assertNull(pair.reason)
                assertEquals(ComparisonStanding.FOLLOWING, pair.standings[0])
                pair.toggleField()
                assertNull(pair.fieldChoice)

                // Ctrl+Shift+K asks once in a comparison.
                val toggle = key(KeyEvent.KEYCODE_K, KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON)
                views[1].dispatchKeyEvent(toggle)
                assertTrue(pair.askingToMirror)
                assertFalse(pair.requestClose())
                assertFalse(pair.askingToMirror || pair.mirrors)
                pair.confirmMirror()
                assertFalse(pair.mirrors)
                pair.mirror()
                pair.confirmMirror()
                assertTrue(pair.mirrors)
                pair.wait { !pair.ticking }
                everything()
                assertTrue(native[0].touches.isNotEmpty() && native[0].keys.isNotEmpty())
                views[1].dispatchKeyEvent(toggle)
                assertFalse(pair.mirrors)
                views[1].dispatchKeyEvent(toggle)
                assertTrue(pair.mirrors)

                // Separate panes start with following when they are linked again.
                pair.useSeparately()
                pair.link(1)
                assertFalse(pair.mirrors)
                pair.useSeparately()
                pair.mirror()
                assertTrue(pair.mirrors)
                close()
            }
        }

    @Test
    fun aNewPaneOnlyFollows() = exercise { pair ->
        val page = pair.pages[0]
        page.failure = "Stopped"
        page.comparison!!.close()
        assertTrue(pair.retry(page))
        assertFalse(pair.mirrors)
        assertNull(pair.reason)
    }

    @Test
    fun navigationDuringAHeldTouchLetsGoOfTheOldPage() = exercise { pair ->
        with(SwipeViews(pair)) {
            for (i in listOf(1, 0)) {
                native.forEach { it.touches.clear() }
                // A stylus presses at once. A finger could still swipe.
                touch(MotionEvent.ACTION_DOWN, 120f, 60f, stylus = true)
                pair.settle()
                assertEquals(
                    "${pair.standings} ${pair.reason} $i",
                    List(2) { listOf(MotionEvent.ACTION_DOWN) },
                    native.map { page -> page.touches.map { it.first } },
                )
                pair.pages[i].started()
                pair.pages[i].committed("https://example.test/next$i", true)
                pair.pages[i].finished(true)
                // Nothing comes up on the page that took its place.
                assertEquals(MotionEvent.ACTION_CANCEL, native[i].touches.last().first)
                touch(MotionEvent.ACTION_UP, 120f, 60f, stylus = true)
                pair.settle()
                assertTrue(native[i].touches.none { it.first == MotionEvent.ACTION_UP })
                assertFalse(views.any { it.pressing })
                assertNull(pair.reason)
                pair.pages[1 - i].started()
                pair.pages[1 - i].committed("https://example.test/next$i", true)
                pair.pages[1 - i].finished(true)
                pair.wait { !pair.ticking }
            }
            close()
        }
    }

    @Test
    fun onlyALinkOpensTheWindowThatAPageAsksFor() = exercise { pair ->
        val native = List(2) { TestComparisonEngine() }
        pair.pages.forEachIndexed { i, page ->
            page.driver = native[i]
            page.lifecycle(true, true)
        }
        // A form with a target of its own. Its address is no page to open.
        pair.pages[1].openLink("https://example.test/order")
        assertTrue(native.all { it.loads.isEmpty() })
        assertEquals(1, pair.refusal!!.pane)
        pair.gesture(1, ComparisonAction.PRESS)
        pair.gesture(1, ComparisonAction.RELEASE)
        pair.settle()
        for (i in 0..1) pair.pages[i].openLink("https://example.test/more")
        // Each press opens one window in its own pane.
        for (i in 0..1) pair.pages[i].openLink("https://example.test/again")
        assertTrue(native.all { it.loads == listOf("https://example.test/more") })
    }

    @Test
    fun noInputReachesAPaneOnAnotherOrigin() = exercise { pair ->
        pair.pages[0].committed("https://other.test/", true)
        pair.gesture(1, ComparisonAction.PRESS)
        pair.gesture(1, ComparisonAction.RELEASE)
        pair.settle()
        assertTrue(ComparisonAction.PRESS in receivers[1].actions)
        assertTrue(receivers[0].actions.isEmpty())
        assertTrue(receivers[0].queries.isEmpty())
        assertNull(pair.reason)
    }

    @Test
    fun reloadReachesBothPanesButNeverTheResultOfAForm() = exercise { pair ->
        val native = List(2) { TestComparisonEngine() }
        pair.pages.forEachIndexed { i, page -> page.driver = native[i] }
        val reload = key(KeyEvent.KEYCODE_R)
        assertTrue(pair.reloadShortcut(reload))
        assertEquals(listOf(1, 1), native.map { it.reloads })
        pair.pages[1].started()
        pair.pages[1].committed("https://example.test/receipt", false)
        pair.pages[1].finished(true)
        assertTrue(pair.reloadShortcut(reload))
        assertEquals(listOf(2, 1), native.map { it.reloads })
        pair.useSeparately()
        pair.use(0)
        assertTrue(pair.reloadShortcut(reload))
        assertEquals(listOf(3, 1), native.map { it.reloads })
    }

    private fun key(code: Int, modifiers: Int = KeyEvent.META_CTRL_ON, repeat: Int = 0) =
        KeyEvent(1L, 3L, KeyEvent.ACTION_DOWN, code, repeat, modifiers)

    @Test
    fun sampleTapOnlyAsksForTheConstantAfterCheckingBothPanes() = exercise { pair ->
        val context = org.robolectric.RuntimeEnvironment.getApplication()
        val native = TestComparisonEngine()
        val view =
            ComparisonView(context, pair, 1, native).apply {
                val size = MeasureSpec.makeMeasureSpec(200, MeasureSpec.EXACTLY)
                measure(size, size)
                layout(0, 0, 200, 200)
            }
        fun tap(action: Int, x: Float = 100f, at: Long = 5L) {
            val event = MotionEvent.obtain(1L, at, action, x, 44f, 0)
            try {
                assertTrue(view.dispatchTouchEvent(event))
            } finally {
                event.recycle()
            }
        }
        fun start() {
            pair.wait { pair.canChooseField }
            view.dispatchKeyEvent(
                key(KeyEvent.KEYCODE_Y, KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON)
            )
            assertNotNull(pair.fieldChoice)
            tap(MotionEvent.ACTION_DOWN)
        }
        start()
        tap(MotionEvent.ACTION_MOVE, 160f)
        tap(MotionEvent.ACTION_UP)
        assertNull(pair.fieldChoice)
        start()
        tap(MotionEvent.ACTION_UP, at = 3000L)
        start()
        tap(MotionEvent.ACTION_CANCEL)
        start()
        assertFalse(pair.requestClose())
        tap(MotionEvent.ACTION_UP)
        assertTrue(receivers.all { it.queries.isEmpty() })
        start()
        tap(MotionEvent.ACTION_UP)
        assertNull(pair.fieldChoice)
        assertTrue(receivers[0].queries.isEmpty())
        fun checkQuery(i: Int, purpose: String) {
            val q = receivers[i].queries.single()
            assertEquals(purpose, q.getString("purpose"))
            assertFalse(q.toString().contains("Café"))
            pair.reply(i)
        }
        checkQuery(1, "SampleField")
        checkQuery(0, "SampleField")
        checkQuery(1, "InsertSample")
        checkQuery(0, "InsertSample")
        assertNull(pair.reason)
        assertFalse(pair.canChooseField)
        pair.wait { !pair.ticking }
        assertTrue(pair.canChooseField)
        assertTrue(receivers.all { it.queries.isEmpty() && it.actions.isEmpty() })
        assertTrue(native.keys.isEmpty() && native.touches.isEmpty() && native.generic.isEmpty())
        view.release()
    }

    @Test
    fun sampleConsentEndsOnBackResizePauseOrAMismatch() = exercise { pair ->
        pair.toggleField()
        val old = requireNotNull(pair.fieldChoice)
        assertFalse(pair.requestClose())
        pair.toggleField()
        pair.sample(1, old, .4, .6)
        pair.inspect()
        assertNull(pair.inspection)
        pair.gesture(1, ComparisonAction.PRESS)
        pair.settle()
        pair.gesture(1, ComparisonAction.RELEASE)
        pair.settle()
        pair.relayout(0)
        assertNull(pair.fieldChoice)
        pair.wait { pair.canChooseField }
        pair.toggleField()
        pair.chooseLeader(0)
        assertNull(pair.fieldChoice)
        pair.toggleField()
        pair.useSeparately()
        assertNull(pair.fieldChoice)
        pair.toggleField()
        assertNull(pair.fieldChoice)
        assertTrue(receivers.all { it.queries.isEmpty() })
        pair.link(1)
        // The sample goes into both pages, so that needs mirroring again.
        assertFalse(pair.canChooseField)
        pair.mirror()
        pair.wait { pair.canChooseField }
        pair.toggleField()
        val choice = requireNotNull(pair.fieldChoice)
        val before = receivers.map { it.actions.size }
        pair.sample(0, choice, .4, .6)
        assertTrue(receivers.all { it.queries.isEmpty() })
        pair.sample(1, choice, .4, .6)
        pair.reply(1)
        // The other pane has a private field there. It gets nothing.
        pair.reply(0, "Sensitive")
        assertTrue(receivers[0].queries.isEmpty())
        pair.settle()
        assertNull(pair.reason)
        assertEquals(before, receivers.map { it.actions.size })
    }

    @Test
    fun leaderShortcutsOnlyWorkWhileLinked() = exercise { pair ->
        assertFalse(pair.leaderShortcut(key(KeyEvent.KEYCODE_1, 0)))
        assertFalse(
            pair.leaderShortcut(
                key(KeyEvent.KEYCODE_1, KeyEvent.META_ALT_ON or KeyEvent.META_CTRL_ON)
            )
        )
        assertFalse(pair.leaderShortcut(key(KeyEvent.KEYCODE_3)))
        assertTrue(pair.leaderShortcut(key(KeyEvent.KEYCODE_1, repeat = 1)))
        assertEquals(1, pair.leader)
        assertTrue(pair.leaderShortcut(key(KeyEvent.KEYCODE_1)))
        assertEquals(0, pair.leader)
        assertFalse(receivers[0].hasKeyFocus)
        receivers[0].hasKeyFocus = true
        assertTrue(pair.leaderShortcut(key(KeyEvent.KEYCODE_2)))
        assertEquals(1, pair.leader)
        assertTrue(receivers[1].hasKeyFocus)
        pair.stopAtPassword()
        assertTrue(pair.leaderShortcut(key(KeyEvent.KEYCODE_1)))
        assertEquals(ComparisonPause.SENSITIVE, pair.reason)
        assertEquals(1, pair.leader)
        pair.useSeparately()
        assertFalse(pair.leaderShortcut(key(KeyEvent.KEYCODE_1)))
        assertTrue(pair.separate)
        assertEquals(1, pair.leader)
        assertTrue(receivers.all { it.actions.isEmpty() && it.queries.isEmpty() })
    }

    @Test
    fun altArrowsMoveBothPanesUntilTheyAreUsedSeparately() = exercise { pair ->
        val context = org.robolectric.RuntimeEnvironment.getApplication()
        val native = List(2) { TestComparisonEngine() }
        val views =
            List(2) { i ->
                pair.pages[i].driver = native[i]
                ComparisonView(context, pair, i, native[i])
            }
        val left = key(KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.META_ALT_ON)
        val right = key(KeyEvent.KEYCODE_DPAD_RIGHT, KeyEvent.META_ALT_ON)
        assertFalse(pair.historyShortcut(key(KeyEvent.KEYCODE_DPAD_LEFT)))
        pair.pages.forEach {
            it.back = true
            it.forward = true
        }
        pair.wait { pair.canChooseField }
        pair.toggleField()
        assertTrue(views[1].dispatchKeyEvent(right))
        assertFalse(pair.requestClose())
        assertTrue(native.all { it.travels.isEmpty() })
        assertTrue(views[1].dispatchKeyEvent(left))
        assertNull(pair.reason)
        assertTrue(views[1].dispatchKeyEvent(KeyEvent.changeAction(left, KeyEvent.ACTION_UP)))
        assertTrue(
            pair.historyShortcut(key(KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.META_ALT_ON, repeat = 1))
        )
        assertTrue(native.all { it.travels == listOf(false) })
        pair.useSeparately()
        pair.use(0)
        assertTrue(views[1].dispatchKeyEvent(right))
        assertEquals(listOf(false, true), native[0].travels)
        assertEquals(listOf(false), native[1].travels)
        assertTrue(native.all { it.keys.isEmpty() })
        assertTrue(receivers.all { it.actions.isEmpty() && it.queries.isEmpty() })
    }

    @Test
    fun returnKeepsBothEnginesAndWaitsForTheLeadingPageBeforeLinking() = exercise { pair ->
        val native = List(2) { TestComparisonEngine() }
        val sites = pair.pages.map { it.sites }
        pair.pages.forEachIndexed { i, page -> page.driver = native[i] }
        pair.requestReturn()
        assertNull(pair.returning)
        pair.useSeparately()
        pair.pages[0].committed("https://example.test/receipt", false)
        pair.pages[1].committed("https://other.test/callback", true)
        assertFalse(pair.ready)
        pair.requestReturn()
        val cancelled = pair.returning!!
        assertFalse(pair.requestClose())
        pair.confirmReturn(cancelled)
        pair.requestReturn()
        val stale = pair.returning!!
        pair.pages[1].committed("https://example.test/arrived", true)
        pair.confirmReturn(stale)
        assertTrue(native.all { it.loads.isEmpty() })
        pair.requestReturn()
        val current = pair.returning!!
        pair.confirmReturn(current)
        pair.confirmReturn(current)
        assertFalse(pair.confirming)
        assertTrue(pair.pages.all { it.loading })
        assertFalse(pair.canReturn)
        pair.pages.forEachIndexed { i, page ->
            assertSame(native[i], page.driver)
            assertSame(sites[i], page.sites)
            assertEquals(listOf(pair.row.url), native[i].loads)
            assertFalse(native[i].closed)
            page.started()
            pair.link(i)
            assertTrue(pair.separate)
            page.committed(pair.row.url, true)
            page.finished(true)
        }
        assertTrue(pair.ready)
        assertTrue(pair.separate)
        pair.link(1)
        assertNull(pair.reason)
        assertTrue(receivers.all { it.actions.isEmpty() })
    }

    @Test
    fun returnCannotSurviveHidingOrReplaceAFailedEngine() = exercise { pair ->
        val native = List(2) { TestComparisonEngine() }
        pair.pages.forEachIndexed { i, page -> page.driver = native[i] }
        pair.stopAtPassword()
        pair.requestReturn()
        val stale = pair.returning!!
        pair.hide()
        assertFalse(pair.confirming)
        pair.confirmReturn(stale)
        pair.pages[1].failure = "Stopped"
        assertFalse(pair.canReturn)
        pair.requestReturn()
        assertFalse(pair.confirming)
        assertTrue(native.all { it.loads.isEmpty() })
    }

    @Test
    fun backMovesBothLinkedPanesAndOnlyTheLastUsedOneWhenSeparate() = exercise { pair ->
        val native = List(2) { TestComparisonEngine() }
        pair.pages.forEachIndexed { i, page -> page.driver = native[i] }
        assertFalse(pair.back())
        // The other pane never moves without the one that leads.
        pair.pages[0].back = true
        assertFalse(pair.back())
        assertTrue(native.all { it.travels.isEmpty() })
        pair.pages[1].back = true
        pair.toggleField()
        assertFalse(pair.back())
        assertFalse(pair.requestClose())
        assertTrue(native.all { it.travels.isEmpty() })

        assertTrue(pair.back())
        assertNull(pair.reason)
        assertTrue(native.all { it.travels == listOf(false) })
        assertTrue(receivers.all { it.actions.isEmpty() && it.queries.isEmpty() })

        pair.useSeparately()
        pair.pages[1].back = false
        pair.pages[1].forward = true
        // Closing now would also discard the earlier page in the other pane.
        assertTrue(pair.back())
        assertEquals(1, pair.historyNote!!.pane)
        assertTrue(native.all { it.travels == listOf(false) })
        pair.use(0)
        assertEquals(0, pair.recent)
        assertTrue(pair.back())
        assertEquals(listOf(false, false), native[0].travels)
        pair.pages[0].back = false
        assertFalse(pair.back())

        assertTrue(pair.travel(1, true))
        assertEquals(listOf(false, true), native[1].travels)
        assertEquals(1, pair.recent)
        assertNull(pair.historyNote)
        pair.requestRestart()
        assertFalse(pair.travel(1, true))
        assertFalse(pair.requestClose())

        val edited = pair.pages[1]
        edited.userInput()
        assertTrue(pair.travel(1, true))
        assertTrue(pair.confirming)
        assertFalse(pair.requestClose())
        assertFalse(pair.confirming)
        val before = native[1].travels.toList()
        assertTrue(pair.travel(1, true))
        val stale = pair.leaving!!
        assertEquals(listOf(1), stale.panes)
        edited.committed("https://example.test/other", true)
        edited.userInput()
        pair.confirmTravel(stale)
        assertFalse(pair.confirming)
        assertEquals(before, native[1].travels)
        assertTrue(pair.travel(1, true))
        val current = pair.leaving!!
        pair.confirmTravel(stale)
        assertSame(current, pair.leaving)
        pair.confirmTravel(current)
        assertFalse(pair.confirming)
        assertEquals(before + true, native[1].travels)
        assertEquals(listOf(false, false), native[0].travels)
    }

    @Test
    fun onlyAGuardedPairCanFreezeWhileTheUnderlyingInputRemainsUntouched() = exercise { pair ->
        pair.inspect()
        val attempt = requireNotNull(pair.inspection)
        assertEquals(1, attempt.leader)
        pair.chooseLeader(0)
        pair.useSeparately()
        pair.requestRestart()
        pair.gesture(1, ComparisonAction.PRESS)
        pair.beginSwipe(1, .2, .5, .2, .8, false)
        assertEquals(1, pair.leader)
        assertNull(pair.reason)
        assertFalse(pair.confirming)
        assertFalse(pair.ticking)
        assertTrue(receivers.all { it.actions.isEmpty() && it.queries.isEmpty() })
        assertFalse(pair.requestClose())
        assertNull(pair.inspection)
        pair.inspect()
        assertNotSame(attempt, pair.inspection)
        pair.relayout(0)
        assertNull(pair.inspection)
        pair.wait { pair.canInspect }
        pair.inspect()
        assertNotNull(pair.inspection)
        pair.hide()
        assertNull(pair.inspection)
        pair.useSeparately()
        pair.inspect()
        assertNull(pair.inspection)
        pair.link(0)
        pair.pages[1].userInput()
        assertFalse(pair.canInspect)
    }

    @Test
    fun anUnansweredInputBlocksCapture() = exercise { pair ->
        pair.gesture(1, ComparisonAction.PRESS)
        pair.inspect()
        assertNull(pair.inspection)
        pair.settle()
        pair.inspect()
        assertNull(pair.inspection)
        pair.gesture(1, ComparisonAction.RELEASE)
        pair.wait { pair.canInspect }
        pair.inspect()
        assertNotNull(pair.inspection)
        pair.close()
        assertNull(pair.inspection)
    }

    private var now = 100L
    private val receivers = List(2) { Receiver() }

    @Test
    fun retryOnlyReplacesADeadRendererAndKeepsTheSiteData() {
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.openUrl("", "https://example.test/")
            val row = core.sidebar().rows.single()
            val sites = MobileSites(UUID.randomUUID().toString())
            val pair = MobileComparison(row, Engine.Gecko, sites, time = { now })
            fun arrive(page: MobileTab, url: String, get: Boolean = true) {
                page.started()
                page.committed(url, get)
                page.finished(true)
            }
            fun stop(page: MobileTab) {
                page.failure = "Load failed"
                page.finished(false)
                // Navigation failures alone do not mean the driver has died.
                assertFalse(pair.canRetry(page))
                assertFalse(pair.retry(page))
                page.comparison!!.close()
                assertTrue(pair.canRetry(page))
            }
            val left = pair.pages[0]
            val right = pair.pages[1]
            arrive(left, "https://example.test/local")
            arrive(right, "https://example.test/next")
            stop(left)
            assertTrue(pair.retry(left))
            assertFalse(pair.retry(left))
            assertFalse(left.alive)
            assertSame(right, pair.pages[1])
            assertNull(pair.reason)
            // It joins the page that leads, unless that came from a form.
            assertEquals("https://example.test/next", pair.pages[0].url)
            arrive(right, "https://example.test/receipt", get = false)
            arrive(pair.pages[0], "https://example.test/next")
            stop(pair.pages[0])
            assertTrue(pair.retry(pair.pages[0]))
            assertEquals(start.url, pair.pages[0].url)
            stop(right)
            assertTrue(pair.retry(right))
            assertEquals(start.url, pair.pages[1].url)
            assertTrue(pair.pages.all { it.alive && it.muted && it.sites === sites })
            assertEquals(start, core.currentVisit(start.id))
            pair.close()
            pair.close()
        }
    }

    private fun exercise(mirror: Boolean = true, block: (MobileComparison) -> Unit) {
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.openUrl("", "https://example.test/")
            val row = core.sidebar().rows.single()
            val test = MobileSites(UUID.randomUUID().toString(), testing = true)
            var exits = 0
            val pair =
                MobileComparison(
                    row,
                    Engine.Gecko,
                    test,
                    {
                        assertSame(test, it)
                        exits++
                    },
                    { now },
                )
            pair.pages.forEachIndexed { i, page ->
                page.started()
                page.committed(row.url, true)
                page.finished(true)
                val receiver = receivers[i]
                pair.attach(i, receiver)
                page.comparison!!.connect(receiver) { json ->
                    receiver.queries.add(JSONObject(json))
                }
            }
            assertTrue(pair.ready)
            assertFalse(pair.mirrors)
            if (mirror) {
                pair.mirror()
                pair.confirmMirror()
                assertTrue(pair.mirrors)
            }
            pair.wait { !pair.ticking }
            receivers.forEach { it.queries.clear() }
            block(pair)
            pair.close()
            pair.close()
            assertEquals(1, exits)
            assertTrue(pair.pages.none { it.alive })
            assertEquals(start, core.currentVisit(start.id))
            assertTrue(core.recent().isEmpty())
            assertEquals(1, core.sidebar().rows.size)
        }
    }

    private fun MobileComparison.reply(
        i: Int,
        fail: String? = null,
        mapped: Pair<Int, Int>? = null,
        flags: Int = 272,
    ) {
        val q = receivers[i].queries.removeAt(0)
        val at =
            if (mapped == null) q.getJSONObject("at")
            else JSONObject().put("x", mapped.first).put("y", mapped.second)
        val result =
            if (fail == null) hit(at.toString(), flags, page = i, beat = ++receivers[i].beat)
            else failed(fail)
        pages[i].comparison!!.receive(
            receivers[i],
            """{"id":${q.getLong("id")},"result":$result}""",
        )
    }

    /** Answer every open question, the leading pane first. */
    private fun MobileComparison.answer(flags: Int = 272): Boolean {
        var any = false
        while (true) {
            val i = listOf(leader, 1 - leader).firstOrNull { receivers[it].queries.isNotEmpty() }
            reply(i ?: return any, flags = flags)
            any = true
        }
    }

    /**
     * A press is looked at twice. Answer until no more questions follow. As long as a finger is
     * down there is always another one, so don't wait for the end of that.
     */
    private fun MobileComparison.settle(flags: Int = 272) {
        var quiet = 0
        repeat(40) {
            quiet = if (answer(flags)) 0 else quiet + 1
            pass()
            if (quiet == 7) return
        }
    }

    /** Wait until the core asks this pane again. */
    private fun MobileComparison.look(i: Int) {
        repeat(20) { if (receivers[i].queries.isEmpty()) pass() }
        assertTrue(receivers[i].queries.isNotEmpty())
    }

    private fun MobileComparison.pass() {
        Thread.sleep(16)
        now += 16
        tick()
    }

    // The core has a monotonic clock of its own. Move the Kotlin clock along.
    private fun MobileComparison.wait(done: () -> Boolean) {
        val deadline = System.nanoTime() + 20_000_000_000L
        while (!done()) {
            assertTrue("No change in time", System.nanoTime() < deadline)
            pass()
            answer()
        }
    }

    /** Press a button of a sign-in form. */
    private fun MobileComparison.stopAtPassword() {
        gesture(leader, ComparisonAction.PRESS)
        reply(leader, flags = 2)
        assertEquals(ComparisonPause.SENSITIVE, reason)
    }

    private inner class SwipeViews(private val pair: MobileComparison, grabs: Boolean = false) {
        val context = org.robolectric.RuntimeEnvironment.getApplication()
        val native = List(2) { TestComparisonEngine(grabs = grabs) }
        val views =
            List(2) { i ->
                ComparisonView(context, pair, i, native[i]).apply {
                    fun exact(n: Int) = MeasureSpec.makeMeasureSpec(n, MeasureSpec.EXACTLY)
                    measure(exact((i + 1) * 200), exact(250))
                    layout(0, 0, (i + 1) * 200, 250)
                }
            }

        fun touch(action: Int, x: Float, y: Float, i: Int = 1, stylus: Boolean = false) {
            val event = MotionEvent.obtain(1L, 5L, action, x, y, 0)
            if (stylus) event.source = android.view.InputDevice.SOURCE_STYLUS
            try {
                views[i].dispatchTouchEvent(event)
            } finally {
                event.recycle()
            }
        }

        fun answer(mapped: Pair<Int, Int>? = null) {
            pair.reply(1)
            pair.reply(0, mapped = mapped)
            pair.settle()
        }

        fun close() = views.forEach { it.release() }
    }

    @Test
    fun aRepeatedTapNeverTakesTheKeyboardFromTheLeadingPane() = exercise { pair ->
        val input = SwipeViews(pair, grabs = true)
        val window = android.widget.FrameLayout(input.context)
        input.views.forEach(window::addView)
        fun tap(i: Int = pair.leader) {
            input.touch(MotionEvent.ACTION_DOWN, 50f, 50f, i)
            input.touch(MotionEvent.ACTION_UP, 50f, 50f, i)
            pair.settle()
        }
        fun focused() = input.views.map { it.hasFocus() }
        tap()
        for (page in input.native)
            assertEquals(1, page.touches.count { it.first == MotionEvent.ACTION_DOWN })
        assertEquals(listOf(false, true), focused())
        // A key of a hardware keyboard needs no focus there.
        for (action in listOf(KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP)) {
            input.views[1].dispatchKeyEvent(KeyEvent(action, KeyEvent.KEYCODE_A))
            pair.settle()
        }
        assertTrue(KeyEvent.KEYCODE_A in input.native[0].keys)
        // The keyboard goes along with the lead.
        pair.wait { !pair.ticking }
        pair.chooseLeader(0)
        assertEquals(listOf(true, false), focused())
        tap()
        assertEquals(listOf(true, false), focused())
        // Each pane takes it while they are used separately.
        pair.useSeparately()
        tap(1)
        assertEquals(listOf(false, true), focused())
        pair.follow()
        assertEquals(0, pair.leader)
        assertEquals(listOf(true, false), focused())
        input.close()
    }

    // WebView has no focus of its own here. The device checks cover it.
    @Test
    fun geckoViewOnlyTakesFocusInTheLeadingPaneWhateverItDrawsOn() = exercise { pair ->
        val context = org.robolectric.RuntimeEnvironment.getApplication()
        for (backend in listOf(GeckoView.BACKEND_TEXTURE_VIEW, GeckoView.BACKEND_SURFACE_VIEW)) {
            val gecko = GeckoSurface(context)
            if (backend != GeckoView.BACKEND_SURFACE_VIEW) gecko.setViewBackend(backend)
            val other = TestComparisonEngine(grabs = true)
            val drivers =
                listOf(
                    other,
                    object : NativePage by TestComparisonEngine() {
                        override fun attach(context: Context): View = gecko
                    },
                )
            val window = android.widget.FrameLayout(context)
            val views =
                drivers.mapIndexed { i, driver ->
                    ComparisonView(context, pair, i, driver).also {
                        window.addView(it)
                        val size = MeasureSpec.makeMeasureSpec(300, MeasureSpec.EXACTLY)
                        it.measure(size, size)
                        it.layout(0, 0, 300, 300)
                    }
                }
            fun touch(i: Int) {
                val event = MotionEvent.obtain(1L, 5L, MotionEvent.ACTION_DOWN, 50f, 50f, 0)
                views[i].getChildAt(0).dispatchTouchEvent(event)
                event.recycle()
            }
            for (lead in listOf(0, 1)) {
                pair.link(lead)
                assertEquals(lead, pair.leader)
                for (i in listOf(lead, 1 - lead)) {
                    touch(i)
                    assertEquals(listOf(lead == 0, lead == 1), views.map { it.hasFocus() })
                }
            }
            views.forEach { it.release() }
        }
    }

    @Test
    fun anAddressThatMayWorkOnceOpensInTheLeadingPaneAlone() {
        Session.open(folder.newFolder().path, null).use { core ->
            val once = "https://example.test/verify?token=abc"
            val welcome = "https://example.test/welcome"
            core.openUrl("", once)
            val sites = MobileSites(UUID.randomUUID().toString())
            val pair =
                MobileComparison(core.sidebar().rows.single(), Engine.Gecko, sites, time = { now })
            fun arrive(i: Int, url: String) {
                pair.pages[i].started()
                pair.pages[i].committed(url, true)
                pair.pages[i].finished(true)
                pair.wait { !pair.ticking }
            }
            val native = List(2) { TestComparisonEngine() }
            pair.pages[1].driver = native[1]
            assertEquals(listOf(true, false), (0..1).map(pair::unopened))
            arrive(1, once)
            assertTrue(pair.unopened(0))
            assertEquals(ComparisonStanding.HELD, pair.standings[0])
            assertFalse(pair.canLead(0))
            // An ordinary page opens in both.
            arrive(1, welcome)
            assertFalse(pair.unopened(0))
            assertEquals(welcome, pair.pages[0].url)
            pair.pages[0].driver = native[0]
            arrive(0, welcome)
            assertEquals(ComparisonStanding.FOLLOWING, pair.standings[0])
            // The same goes for a return to the start.
            pair.useSeparately()
            pair.requestReturn()
            pair.confirmReturn(pair.returning!!)
            assertEquals(listOf(once), native[1].loads)
            assertTrue(native[0].loads.isEmpty())
            arrive(1, once)
            pair.link(1)
            assertEquals(ComparisonStanding.HELD, pair.standings[0])
            pair.close()
        }
    }

    @Test
    fun aFingerHeldThroughARelayoutCannotClickTheNewDocument() = exercise { pair ->
        with(SwipeViews(pair)) {
            for (layout in listOf(true, false)) {
                touch(MotionEvent.ACTION_DOWN, 120f, 60f)
                assertTrue(views[1].pressing)
                if (layout) pair.relayout(1)
                else {
                    pair.pages[1].started()
                    pair.pages[1].committed("https://example.test/next", true)
                    pair.pages[1].finished(true)
                }
                assertFalse(views[1].pressing)
                touch(MotionEvent.ACTION_UP, 120f, 60f)
            }
            assertTrue(receivers.all { it.queries.isEmpty() })
            assertTrue(native.all { it.touches.isEmpty() })
            assertNull(pair.reason)
            close()
        }
    }

    @Test
    fun resizingWhileTheOtherPaneAnswersAsksAgainInItsNewLayout() = exercise { pair ->
        with(SwipeViews(pair)) {
            touch(MotionEvent.ACTION_DOWN, 120f, 60f)
            touch(MotionEvent.ACTION_UP, 120f, 60f)
            pair.reply(1)
            val stale = receivers[0].queries.single()

            val width = MeasureSpec.makeMeasureSpec(300, MeasureSpec.EXACTLY)
            val height = MeasureSpec.makeMeasureSpec(250, MeasureSpec.EXACTLY)
            views[0].measure(width, height)
            views[0].layout(0, 0, 300, 250)
            assertNull(pair.reason)
            // The old answer must not satisfy the new query.
            pair.reply(0)
            assertTrue(native[0].touches.isEmpty())
            assertEquals("Press", stale.getString("purpose"))
            pair.wait { !pair.ticking }
            native.forEach { child ->
                assertEquals(
                    listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP),
                    child.touches.map { it.first },
                )
            }
            close()
        }
    }

    @Test
    fun aFlickCanStartOnTheReleaseButNeverTurnsIntoAnUncheckedTap() = exercise { pair ->
        with(SwipeViews(pair)) {
            touch(MotionEvent.ACTION_DOWN, 168f, 100f)
            touch(MotionEvent.ACTION_UP, 40f, 105f)
            assertEquals("PanX", receivers[1].queries.single().getString("purpose"))
            answer()
            assertNull(pair.reason)
            native.forEachIndexed { index, page ->
                val expected =
                    listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_MOVE, MotionEvent.ACTION_UP)
                assertEquals(expected, page.touches.map { it.first })
                assertEquals(
                    -64f * (index + 1),
                    page.touches.last().second - page.touches.first().second,
                    .02f,
                )
            }
            pair.wait { !pair.ticking }

            // The very first batched sample crosses slop vertically. The next is
            // horizontal and the release has returned to the original point.
            touch(MotionEvent.ACTION_DOWN, 140f, 140f)
            val move = MotionEvent.obtain(1, 4, MotionEvent.ACTION_MOVE, 140f, 40f, 0)
            move.addBatch(5L, 40f, 140f, 1f, 1f, 0)
            views[1].dispatchTouchEvent(move)
            move.recycle()
            touch(MotionEvent.ACTION_UP, 140f, 140f)
            assertEquals("PanY", receivers[1].queries.single().getString("purpose"))
            answer()
            assertEquals(MotionEvent.ACTION_UP, native[1].touches.last().first)
            assertFalse(views.any { it.pressing })
            assertNull(pair.reason)
            close()
        }
    }

    @Test
    fun onlyAConfirmedScrollCanRunPastTheEdgeOfTheLeadingPane() = exercise { pair ->
        with(SwipeViews(pair)) {
            touch(MotionEvent.ACTION_DOWN, 168f, 130f)
            touch(MotionEvent.ACTION_MOVE, 168f, 65f)
            answer()
            touch(MotionEvent.ACTION_MOVE, 163f, -5f)
            touch(MotionEvent.ACTION_UP, 163f, -12f)
            assertNull(pair.reason)
            assertFalse(views.any { it.pressing })
            assertTrue(native.all { it.touches.last().first == MotionEvent.ACTION_UP })
            pair.wait { !pair.ticking }
            val before = native.map { it.touches.size }
            touch(MotionEvent.ACTION_DOWN, 168f, 130f)
            touch(MotionEvent.ACTION_UP, 164f, -12f)
            assertNull(pair.reason)
            assertEquals(before, native.map { it.touches.size })
            assertTrue(receivers.all { it.queries.isEmpty() })
            close()
        }
    }

    @Test
    fun aSwipeUnderSlopInTheNarrowerPaneNeverBecomesATapThere() = exercise { pair ->
        with(SwipeViews(pair)) {
            val slop = android.view.ViewConfiguration.get(context).scaledTouchSlop
            touch(MotionEvent.ACTION_DOWN, 20f, 100f)
            touch(MotionEvent.ACTION_UP, 20f + slop * 1.5f, 100f)
            answer()
            assertNull(pair.reason)
            assertEquals(MotionEvent.ACTION_UP, native[1].touches.last().first)
            assertEquals(MotionEvent.ACTION_CANCEL, native[0].touches.last().first)
            assertTrue(native[0].touches.none { it.first == MotionEvent.ACTION_UP })
            close()
        }
    }

    @Test
    fun aSlowSwipeStartsLaterInTheNarrowerPane() = exercise { pair ->
        with(SwipeViews(pair)) {
            val slop = android.view.ViewConfiguration.get(context).scaledTouchSlop
            touch(MotionEvent.ACTION_DOWN, 20f, 100f)
            touch(MotionEvent.ACTION_MOVE, 20f + slop * 1.5f, 100f)
            answer()
            assertEquals(1, native[0].touches.size)
            touch(MotionEvent.ACTION_MOVE, 20f + slop * 4f, 100f)
            touch(MotionEvent.ACTION_UP, 20f + slop * 4f, 100f)
            pair.settle()
            assertNull(pair.reason)
            val expected =
                listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_MOVE, MotionEvent.ACTION_UP)
            assertEquals(expected, native[0].touches.map { it.first })
            close()
        }
    }

    @Test
    fun aSliderDragFollowsTheControlInsteadOfScrolling() = exercise { pair ->
        with(SwipeViews(pair)) {
            touch(MotionEvent.ACTION_DOWN, 190f, 100f)
            touch(MotionEvent.ACTION_MOVE, 60f, 105f)
            touch(MotionEvent.ACTION_UP, 60f, 105f)
            pair.reply(1, "Control")
            assertEquals("Press", receivers[1].queries.single().getString("purpose"))
            pair.settle()
            assertNull(pair.reason)
            for (page in native) {
                assertEquals(MotionEvent.ACTION_DOWN, page.touches.first().first)
                assertEquals(MotionEvent.ACTION_UP, page.touches.last().first)
            }
            close()
        }
    }

    @Test
    fun swipeAlignmentUsesLeadingTouchDownPointAndIgnoresTapsAndCancelledSwipes() =
        exercise { pair ->
            val input = SwipeViews(pair)
            val views = input.views
            val native = input.native
            val context = input.context
            fun touch(action: Int, x: Float, y: Float) = input.touch(action, x, y)
            fun answer(mapped: Pair<Int, Int>? = null) = input.answer(mapped)
            fun ratio(v: Double) = (v * 65535).roundToInt()

            // Wait for the core's monotonic clock. The Kotlin test clock only schedules ticks.
            fun checkAlignment(axis: String, x: Double, y: Double) {
                val deadline = System.nanoTime() + 2_000_000_000L
                while (receivers[1].queries.isEmpty() && System.nanoTime() < deadline) {
                    Thread.sleep(16)
                    pair.tick()
                }
                val measure = receivers[1].queries.single()
                assertEquals("Measure$axis", measure.getString("purpose"))
                assertEquals(ratio(x), measure.getJSONObject("at").getInt("x"))
                assertEquals(ratio(y), measure.getJSONObject("at").getInt("y"))
                pair.reply(1)
                assertEquals("Align$axis", receivers[0].queries.single().getString("purpose"))
                pair.reply(0)
                assertNull(pair.reason)
                pair.wait { !pair.ticking }
            }

            // Vertical swipe crosses unrelated rows before the two pages answer.
            touch(MotionEvent.ACTION_DOWN, 80f, 50f)
            assertTrue(receivers.all { it.queries.isEmpty() })
            touch(MotionEvent.ACTION_MOVE, 80f, 190f)
            touch(MotionEvent.ACTION_UP, 80f, 220f)
            assertTrue(native.all { it.touches.isEmpty() })
            assertEquals("PanY", receivers[1].queries.single().getString("purpose"))
            answer(mapped = 52428 to 45875)
            val swipe =
                listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_MOVE, MotionEvent.ACTION_UP)
            assertTrue(native.all { it.touches.map { e -> e.first } == swipe })
            assertTrue(native[0].touches.all { abs(it.second - 160f) < .02f })
            assertTrue(receivers.all { it.queries.isEmpty() })
            checkAlignment("Y", 0.2, 0.2)

            // The release can be outside the follower. Keep the signed displacement.
            touch(MotionEvent.ACTION_DOWN, 60f, 100f)
            touch(MotionEvent.ACTION_MOVE, 340f, 110f)
            assertEquals("PanX", receivers[1].queries.single().getString("purpose"))
            answer(mapped = 40000 to 50000)
            touch(MotionEvent.ACTION_UP, 340f, 110f)
            val follower = native[0].touches.takeLast(3)
            assertEquals(swipe, follower.map { it.first })
            assertEquals(140f, follower.last().second - follower.first().second, .02f)
            assertTrue(follower.last().second > views[0].width)
            checkAlignment("X", 0.15, 0.4)

            // A tap (with or without movement within slop) after a swipe never triggers alignment.
            touch(MotionEvent.ACTION_DOWN, 120f, 60f)
            touch(MotionEvent.ACTION_UP, 120f, 60f)
            pair.settle()
            now += 700
            pair.tick()
            assertTrue(receivers.all { it.queries.isEmpty() })

            touch(MotionEvent.ACTION_DOWN, 120f, 60f)
            touch(MotionEvent.ACTION_MOVE, 121f, 60f)
            assertTrue(receivers.all { it.queries.isEmpty() })
            touch(MotionEvent.ACTION_UP, 121f, 60f)
            pair.settle()
            now += 700
            pair.tick()
            assertTrue(receivers.all { it.queries.isEmpty() })

            // Cancellation mid-swipe cancels both children and never aligns.
            touch(MotionEvent.ACTION_DOWN, 80f, 50f)
            touch(MotionEvent.ACTION_MOVE, 80f, 220f)
            answer()
            touch(MotionEvent.ACTION_CANCEL, 80f, 220f)
            assertNull(pair.reason)
            assertTrue(native.all { it.touches.last().first == MotionEvent.ACTION_CANCEL })
            assertFalse(views[1].pressing)
            now += 700
            pair.tick()
            assertTrue(receivers.all { it.queries.isEmpty() })
            assertFalse(
                views[1].deliver(ComparisonStep(1, ComparisonAction.RELEASE, 0.2, 0.88, 0, 0, null))
            )
            now += 700
            pair.tick()
            assertTrue(receivers.all { it.queries.isEmpty() })

            // A tap after a cancelled swipe also produces no alignment.
            touch(MotionEvent.ACTION_DOWN, 80f, 50f)
            touch(MotionEvent.ACTION_UP, 80f, 50f)
            pair.settle()
            now += 700
            pair.tick()
            assertTrue(receivers.all { it.queries.isEmpty() })

            // Direct CANCEL step mid-swipe clears swipe state and blocks stale release.
            assertTrue(
                views[1].deliver(ComparisonStep(1, ComparisonAction.PRESS, 0.25, 0.25, 0, 0, null))
            )
            assertTrue(
                views[1].deliver(ComparisonStep(1, ComparisonAction.MOVE, 0.25, 0.9, 0, 0, null))
            )
            assertTrue(
                views[1].deliver(ComparisonStep(1, ComparisonAction.CANCEL, 0.0, 0.0, 0, 0, null))
            )
            assertFalse(views[1].pressing)
            assertFalse(
                views[1].deliver(ComparisonStep(1, ComparisonAction.RELEASE, 0.25, 0.9, 0, 0, null))
            )
            now += 700
            pair.tick()
            assertTrue(receivers.all { it.queries.isEmpty() })

            // Clamp ordinary points and reject non-finite coordinates.
            assertFalse(
                views[1].deliver(
                    ComparisonStep(1, ComparisonAction.PRESS, Double.NaN, 0.5, 0, 0, null)
                )
            )
            assertFalse(views[1].pressing)
            assertTrue(
                views[1].deliver(ComparisonStep(1, ComparisonAction.PRESS, -0.25, 1.25, 0, 0, null))
            )
            assertTrue(
                views[1].deliver(ComparisonStep(1, ComparisonAction.MOVE, 0.2, 0.2, 0, 0, null))
            )
            assertTrue(
                views[1].deliver(ComparisonStep(1, ComparisonAction.RELEASE, 0.2, 0.2, 0, 0, null))
            )
            now += 700
            pair.tick()
            assertEquals(0f, native[1].touches.takeLast(3).first().second, .01f)
            assertTrue(receivers.all { it.queries.isEmpty() })

            views.forEach { it.release() }

            // A child that rejects ACTION_DOWN does not stick pressing or align on release.
            val rejecting =
                object : NativePage {
                    override fun attach(context: Context): View =
                        object : View(context) {
                            override fun dispatchTouchEvent(event: MotionEvent) = false
                        }

                    override fun release(view: View) = Unit

                    override fun present(visible: Boolean, focused: Boolean) = Unit

                    override fun go(url: String) = Unit

                    override fun stop() = Unit

                    override fun reload() = Unit

                    override fun back() = Unit

                    override fun forward() = Unit

                    override fun find(text: String, backward: Boolean) = Unit

                    override fun close() = Unit
                }
            val rejectedView =
                ComparisonView(context, pair, 1, rejecting).apply {
                    val spec = MeasureSpec.makeMeasureSpec(200, MeasureSpec.EXACTLY)
                    measure(spec, spec)
                    layout(0, 0, 200, 200)
                }
            assertFalse(
                rejectedView.deliver(
                    ComparisonStep(1, ComparisonAction.PRESS, 0.2, 0.2, 0, 0, null)
                )
            )
            assertFalse(rejectedView.pressing)
            assertFalse(
                rejectedView.deliver(
                    ComparisonStep(1, ComparisonAction.RELEASE, 0.2, 0.8, 0, 0, null)
                )
            )
            now += 700
            pair.tick()
            assertTrue(receivers.all { it.queries.isEmpty() })
            rejectedView.release()
        }

    @Test
    fun aDragOnAControlReachesBothPanesInOrder() = exercise { pair ->
        val sequence =
            listOf(ComparisonAction.PRESS, ComparisonAction.MOVE, ComparisonAction.RELEASE)
        pair.gesture(0, ComparisonAction.PRESS)
        assertTrue(receivers.all { it.queries.isEmpty() })
        sequence.forEach { pair.gesture(1, it) }
        assertEquals(1, receivers[1].queries.size)
        assertTrue(receivers.all { it.actions.isEmpty() })
        pair.settle()
        for (receiver in receivers) {
            assertEquals(ComparisonAction.PRESS, receiver.actions.first())
            assertEquals(ComparisonAction.RELEASE, receiver.actions.last())
        }
        pair.wait { !pair.ticking }
        pair.link(0)
        pair.gesture(0, ComparisonAction.TAB)
        pair.settle()
        assertTrue(receivers.all { it.actions.last() == ComparisonAction.TAB })
    }

    @Test
    fun aMissedClickIsMarkedUntilTheUserLinksAgain() = exercise { pair ->
        pair.gesture(1, ComparisonAction.PRESS, 0.4, 0.7)
        pair.gesture(1, ComparisonAction.RELEASE, 0.4, 0.7)
        val deadline = System.nanoTime() + 20_000_000_000L
        while (pair.standings[0] != ComparisonStanding.LEFT_OUT) {
            assertTrue(System.nanoTime() < deadline)
            while (receivers[1].queries.isNotEmpty()) pair.reply(1)
            while (receivers[0].queries.isNotEmpty()) pair.reply(0, "Control")
            Thread.sleep(16)
            now += 16
            pair.tick()
        }
        assertNull(pair.reason)
        val point = requireNotNull(pair.mismatchPoint)
        assertEquals(.4, point.x, .0001)
        assertEquals(.7, point.y, .0001)
        assertTrue(receivers[0].actions.isEmpty())
        assertEquals(ComparisonAction.RELEASE, receivers[1].actions.last())

        // Choosing to mirror once more brings the pane back.
        pair.mirror()
        pair.gesture(1, ComparisonAction.PRESS)
        pair.gesture(1, ComparisonAction.RELEASE)
        pair.settle()
        assertNull(pair.mismatchPoint)
        assertEquals(ComparisonStanding.FOLLOWING, pair.standings[0])
        assertEquals(ComparisonAction.RELEASE, receivers[0].actions.last())
        pair.useSeparately()
        assertTrue(pair.separate)
        pair.chooseLeader(0)
        assertTrue(pair.separate)
        assertEquals(1, pair.leader)
        // Different addresses no longer keep the panes apart.
        pair.pages[1].committed("https://example.test/other", true)
        pair.link(0)
        assertFalse(pair.separate)
        assertEquals(0, pair.leader)
    }

    @Test
    fun resizingTheLeadingPaneLetsGoInBothPanesWithoutPausing() = exercise { pair ->
        pair.gesture(1, ComparisonAction.PRESS)
        pair.settle()
        pair.relayout(1)
        pair.settle()
        assertNull(pair.reason)
        assertTrue(
            receivers.all { ComparisonAction.RELEASE !in it.actions && it.cancelCount > 0 }
        )
        pair.pages[1].userInput()
        pair.stopAtPassword()
        assertFalse(pair.requestClose())
        assertTrue(pair.confirming)
        assertFalse(pair.requestClose())
        assertFalse(pair.confirming)
    }

    private fun twoFingerEvent(
        action: Int,
        x0: Float,
        y0: Float,
        x1: Float,
        y1: Float,
    ): MotionEvent {
        val props =
            arrayOf(
                MotionEvent.PointerProperties().apply {
                    id = 0
                    toolType = MotionEvent.TOOL_TYPE_FINGER
                },
                MotionEvent.PointerProperties().apply {
                    id = 1
                    toolType = MotionEvent.TOOL_TYPE_FINGER
                },
            )
        val coords =
            arrayOf(
                MotionEvent.PointerCoords().apply {
                    x = x0
                    y = y0
                },
                MotionEvent.PointerCoords().apply {
                    x = x1
                    y = y1
                },
            )
        return MotionEvent.obtain(
            1L,
            5L,
            action,
            2,
            props,
            coords,
            0,
            0,
            1f,
            1f,
            0,
            0,
            android.view.InputDevice.SOURCE_TOUCHSCREEN,
            0,
        )
    }

    @Test
    fun leaderSwitchWaitsForInFlightTapAndSampleInsertionProbes() = exercise { pair ->
        with(SwipeViews(pair)) {
            // Quick tap released before renderer hit-test answers.
            touch(MotionEvent.ACTION_DOWN, 120f, 60f)
            touch(MotionEvent.ACTION_UP, 120f, 60f)
            assertFalse(views.any { it.pressing })
            pair.chooseLeader(0)
            assertEquals(1, pair.leader)
            views[1].dispatchKeyEvent(key(KeyEvent.KEYCODE_1))
            assertEquals(1, pair.leader)
            pair.settle()
            assertTrue(
                native.all {
                    it.touches.map { e -> e.first } ==
                        listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP)
                }
            )
            pair.wait { !pair.ticking }
            pair.chooseLeader(0)
            assertEquals(0, pair.leader)
            pair.wait { pair.canChooseField }

            // Sample insertion in flight cannot be silently cleared by switching leaders.
            pair.toggleField()
            touch(MotionEvent.ACTION_DOWN, 80f, 60f, i = 0)
            touch(MotionEvent.ACTION_UP, 80f, 60f, i = 0)
            pair.chooseLeader(1)
            assertEquals(0, pair.leader)
            pair.settle()
            assertNull(pair.reason)
            assertEquals(0, pair.leader)
            close()
        }
    }

    @Test
    fun multiTouchEndsALinkedSwipeAndCancelsSampleChoiceWithoutDelivery() = exercise { pair ->
        with(SwipeViews(pair)) {
            val pointerDown =
                MotionEvent.ACTION_POINTER_DOWN or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)
            // A second finger mid-swipe cancels both children. Input stays linked.
            touch(MotionEvent.ACTION_DOWN, 80f, 50f)
            touch(MotionEvent.ACTION_MOVE, 80f, 190f)
            answer()
            val pinch = twoFingerEvent(pointerDown, 80f, 190f, 180f, 190f)
            try {
                views[1].dispatchTouchEvent(pinch)
            } finally {
                pinch.recycle()
            }
            assertNull(pair.reason)
            assertFalse(views.any { it.pressing })
            assertTrue(native.all { it.touches.last().first == MotionEvent.ACTION_CANCEL })
            touch(MotionEvent.ACTION_UP, 80f, 190f)
            assertTrue(native.all { it.touches.none { e -> e.first == MotionEvent.ACTION_UP } })

            // Multi-touch during sample field selection cancels choice without querying or
            // clicking.
            pair.wait { pair.canChooseField }
            pair.toggleField()
            touch(MotionEvent.ACTION_DOWN, 120f, 60f)
            val second = twoFingerEvent(pointerDown, 120f, 60f, 180f, 60f)
            try {
                views[1].dispatchTouchEvent(second)
            } finally {
                second.recycle()
            }
            assertNull(pair.fieldChoice)
            touch(MotionEvent.ACTION_UP, 120f, 60f)
            assertTrue(receivers.all { it.queries.isEmpty() })
            assertTrue(native.all { it.touches.none { e -> e.first == MotionEvent.ACTION_UP } })
            close()
        }
    }

    @Test
    fun relinkingOrBlockingMidSeparatePinchCancelsChildAndResizeStopsInspection() =
        exercise { pair ->
            with(SwipeViews(pair)) {
                val pointerDown =
                    MotionEvent.ACTION_POINTER_DOWN or
                        (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)
                // Active separate-mode pinch receives ACTION_CANCEL when re-linking.
                pair.useSeparately()
                touch(MotionEvent.ACTION_DOWN, 120f, 60f)
                val pinch = twoFingerEvent(pointerDown, 120f, 60f, 180f, 60f)
                try {
                    views[1].dispatchTouchEvent(pinch)
                } finally {
                    pinch.recycle()
                }
                pair.link(1)
                assertEquals(MotionEvent.ACTION_CANCEL, native[1].touches.last().first)
                assertTrue(native[0].touches.isEmpty())

                // Reflow/resize during pixel inspection dismisses inspection cleanly.
                pair.wait { pair.canInspect }
                pair.inspect()
                assertNotNull(pair.inspection)
                val w = MeasureSpec.makeMeasureSpec(300, MeasureSpec.EXACTLY)
                val h = MeasureSpec.makeMeasureSpec(250, MeasureSpec.EXACTLY)
                views[0].measure(w, h)
                views[0].layout(0, 0, 300, 250)
                assertNull(pair.inspection)
                close()
            }
        }
}
