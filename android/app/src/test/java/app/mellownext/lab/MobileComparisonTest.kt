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
import org.robolectric.annotation.Config

@RunWith(BrowserTestRunner::class)
@Config(application = StorageTestApplication::class, sdk = [35])
class MobileComparisonTest {
    @get:Rule val folder = TemporaryFolder()

    class Receiver : ComparisonOutput {
        val actions = mutableListOf<ComparisonAction>()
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

        override fun cancel() {
            cancelCount++
        }
    }

    @Test
    fun onlyCheckedEventsReachTheTwoNativeChildrenAtTheirOwnScale() = exercise { pair ->
        val context = org.robolectric.RuntimeEnvironment.getApplication()
        val native = List(2) { TestComparisonEngine() }
        val views =
            List(2) { i ->
                ComparisonView(context, pair, i, native[i]).apply {
                    fun exact(n: Int) = MeasureSpec.makeMeasureSpec(n, MeasureSpec.EXACTLY)
                    measure(exact((i + 1) * 200), exact(250))
                    layout(0, 0, (i + 1) * 200, 250)
                }
            }
        fun tap(action: Int, i: Int = 1) {
            val event = MotionEvent.obtain(1L, 5L, action, 100f, 44f, 0)
            try {
                views[i].dispatchTouchEvent(event)
            } finally {
                event.recycle()
            }
        }
        fun answer() {
            pair.reply(1)
            pair.reply(0)
        }
        tap(MotionEvent.ACTION_DOWN, 0)
        tap(MotionEvent.ACTION_DOWN)
        pair.chooseLeader(0)
        assertEquals(1, pair.leader)
        tap(MotionEvent.ACTION_UP)
        assertTrue(native.all { it.touches.isEmpty() })
        answer()
        answer()
        native.forEachIndexed { i, child ->
            assertEquals(
                listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP),
                child.touches.map { it.first },
            )
            assertEquals((i + 1) * 50f, child.touches.first().second, .01f)
        }
        pair.gesture(1, ComparisonAction.WHEEL, 0.2, 0.6, 0, -120)
        answer()
        pair.gesture(1, ComparisonAction.MOVE)
        answer()
        assertTrue(
            native.all {
                it.generic == listOf(MotionEvent.ACTION_SCROLL, MotionEvent.ACTION_HOVER_MOVE)
            }
        )
        views[1].dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_CTRL_LEFT))
        views[1].dispatchKeyEvent(key(KeyEvent.KEYCODE_1))
        assertEquals(0, pair.leader)
        views[0].dispatchKeyEvent(key(KeyEvent.KEYCODE_2))
        assertEquals(1, pair.leader)
        assertNull(pair.reason)
        assertTrue(native.all { it.keys.isEmpty() })
        views[1].dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_RIGHT))
        answer()
        assertTrue(
            native.all {
                it.keys == listOf(KeyEvent.KEYCODE_DPAD_RIGHT, KeyEvent.KEYCODE_DPAD_RIGHT)
            }
        )
        tap(MotionEvent.ACTION_DOWN)
        assertTrue(receivers.all { it.queries.isEmpty() })
        // A mouse press still goes through immediately after matching both controls.
        tap(MotionEvent.ACTION_CANCEL)
        assertNull(pair.reason)
        val mouse = MotionEvent.obtain(1L, 5L, MotionEvent.ACTION_DOWN, 100f, 44f, 0)
        mouse.source = android.view.InputDevice.SOURCE_MOUSE
        views[1].dispatchTouchEvent(mouse)
        mouse.recycle()
        answer()
        pair.chooseLeader(0)
        assertEquals(1, pair.leader)
        tap(MotionEvent.ACTION_CANCEL)
        assertTrue(native.all { it.touches.last().first == MotionEvent.ACTION_CANCEL })
        tap(MotionEvent.ACTION_DOWN)
        assertEquals(ComparisonPause.INTERRUPTED, pair.reason)
        assertTrue(native.all { it.touches.size == 4 })
        pair.link(1)
        views[1].dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_A))
        assertEquals(ComparisonPause.SENSITIVE, pair.reason)
        assertTrue(native.none { KeyEvent.KEYCODE_A in it.keys })
        pair.useSeparately()
        tap(MotionEvent.ACTION_DOWN)
        tap(MotionEvent.ACTION_UP)
        assertEquals(6, native[1].touches.size)
        assertEquals(4, native[0].touches.size)
        views.forEach { it.release() }
        assertTrue(native.all { it.released })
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
        checkQuery(0, "InsertSample")
        checkQuery(1, "InsertSample")
        assertNull(pair.reason)
        assertFalse(pair.canChooseField)
        now += 1200
        pair.tick()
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
        pair.invalidate(0, true)
        assertNull(pair.fieldChoice)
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
        pair.toggleField()
        val choice = requireNotNull(pair.fieldChoice)
        pair.sample(0, choice, .4, .6)
        assertTrue(receivers.all { it.queries.isEmpty() })
        pair.sample(1, choice, .4, .6)
        pair.reply(1)
        pair.reply(0, "Sensitive")
        assertEquals(ComparisonPause.SENSITIVE, pair.reason)
        assertTrue(receivers.all { it.queries.isEmpty() && it.actions.isEmpty() })
        assertFalse(pair.canChooseField)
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
        pair.interrupt(1, ComparisonPause.FOCUS)
        assertTrue(pair.leaderShortcut(key(KeyEvent.KEYCODE_1)))
        assertEquals(ComparisonPause.FOCUS, pair.reason)
        assertEquals(1, pair.leader)
        pair.useSeparately()
        assertFalse(pair.leaderShortcut(key(KeyEvent.KEYCODE_1)))
        assertTrue(pair.separate)
        assertEquals(1, pair.leader)
        assertTrue(receivers.all { it.actions.isEmpty() && it.queries.isEmpty() })
    }

    @Test
    fun altArrowsOnlyMoveTheLastUsedComparisonPane() = exercise { pair ->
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
        assertTrue(views[1].dispatchKeyEvent(left))
        assertNull(pair.reason)
        pair.pages.forEach {
            it.back = true
            it.forward = true
        }
        pair.toggleField()
        assertTrue(views[1].dispatchKeyEvent(right))
        assertNull(pair.reason)
        assertFalse(pair.requestClose())
        assertTrue(native.all { it.travels.isEmpty() })
        assertTrue(views[1].dispatchKeyEvent(left))
        assertTrue(pair.separate)
        assertTrue(views[1].dispatchKeyEvent(KeyEvent.changeAction(left, KeyEvent.ACTION_UP)))
        assertTrue(
            pair.historyShortcut(key(KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.META_ALT_ON, repeat = 1))
        )
        assertEquals(listOf(false), native[1].travels)
        pair.use(0)
        assertTrue(views[1].dispatchKeyEvent(right))
        assertEquals(listOf(true), native[0].travels)
        assertEquals(listOf(false), native[1].travels)
        assertTrue(native.all { it.keys.isEmpty() })
        assertTrue(receivers.all { it.actions.isEmpty() && it.queries.isEmpty() })
    }

    @Test
    fun returnKeepsBothEnginesAndWaitsForTwoShareablePagesBeforeLinking() = exercise { pair ->
        val native = List(2) { TestComparisonEngine() }
        val sites = pair.pages.map { it.sites }
        pair.pages.forEachIndexed { i, page -> page.driver = native[i] }
        pair.requestReturn()
        assertNull(pair.returning)
        pair.useSeparately()
        pair.pages[0].committed("https://example.test/receipt", false)
        pair.pages[1].committed("https://other.test/callback", true)
        assertFalse(pair.ready)
        pair.link(0)
        assertTrue(pair.separate)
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
            pair.link(1)
            assertTrue(pair.separate)
            page.started()
            page.committed(pair.row.url, true)
            page.finished(true)
        }
        assertTrue(pair.ready)
        assertTrue(pair.separate)
        pair.link(1)
        assertNull(pair.reason)
        assertTrue(receivers.all { it.actions.isEmpty() && it.queries.isEmpty() })
    }

    @Test
    fun returnCannotSurviveHidingOrReplaceAFailedEngine() = exercise { pair ->
        val native = List(2) { TestComparisonEngine() }
        pair.pages.forEachIndexed { i, page -> page.driver = native[i] }
        pair.interrupt(1, ComparisonPause.FOCUS)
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
    fun backMovesOnePaneThroughItsOwnHistoryAndNeverTheOther() = exercise { pair ->
        val native = List(2) { TestComparisonEngine() }
        pair.pages.forEachIndexed { i, page -> page.driver = native[i] }
        assertFalse(pair.back())
        pair.pages.forEach { it.back = true }
        pair.toggleField()
        assertFalse(pair.back())
        assertFalse(pair.requestClose())
        assertTrue(native.all { it.travels.isEmpty() })
        assertNull(pair.reason)

        assertTrue(pair.back())
        assertTrue(pair.separate)
        assertEquals(listOf(false), native[1].travels)
        assertTrue(native[0].travels.isEmpty())
        assertTrue(receivers.all { it.actions.isEmpty() && it.queries.isEmpty() })
        assertTrue(pair.historyNote!!.let { it.pane == 1 && it.moved && !it.forward })
        pair.pages[1].run {
            back = false
            forward = true
            started()
            committed(url, true)
            finished(true)
        }
        assertTrue(pair.separate)

        // Closing now would also discard the earlier page in the other pane.
        assertTrue(pair.back())
        assertFalse(pair.historyNote!!.moved)
        assertEquals(listOf(false), native[1].travels)
        assertTrue(native[0].travels.isEmpty())
        pair.use(0)
        assertEquals(0, pair.recent)
        assertTrue(pair.back())
        assertEquals(listOf(false), native[0].travels)
        pair.pages[0].back = false
        assertFalse(pair.back())

        assertTrue(pair.travel(1, true))
        assertEquals(listOf(false, true), native[1].travels)
        assertEquals(1, pair.recent)
        assertNull(pair.historyNote)
        pair.requestRestart()
        assertFalse(pair.travel(1, true))
        assertFalse(pair.requestClose())
        pair.link(0)
        assertNull(pair.reason)
        pair.use(1)
        assertEquals(0, pair.recent)
        assertTrue(pair.travel(1, true))
        assertTrue(pair.separate)
        assertTrue(pair.historyNote!!.forward)
        assertEquals(listOf(false), native[0].travels)
        assertTrue(receivers.all { it.actions.isEmpty() && it.queries.isEmpty() })

        val edited = pair.pages[1]
        edited.userInput()
        assertTrue(pair.travel(1, true))
        assertTrue(pair.confirming)
        assertFalse(pair.requestClose())
        assertFalse(pair.confirming)
        val before = native[1].travels.toList()
        assertTrue(pair.travel(1, true))
        val stale = pair.leaving!!
        edited.committed("${edited.url}#next", true, sameDocument = true)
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
        assertEquals(listOf(false), native[0].travels)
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
        pair.interrupt(1, ComparisonPause.CONTROL)
        pair.inspect()
        assertNotNull(pair.inspection)
        pair.invalidate(0, true)
        assertNull(pair.inspection)
        assertEquals(ComparisonPause.CONTROL, pair.reason)
        pair.inspect()
        assertNotSame(attempt, pair.inspection)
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
        pair.interrupt(1)
        pair.inspect()
        assertNotNull(pair.inspection)
        pair.close()
        assertNull(pair.inspection)
    }

    private var now = 100L
    private val receivers = List(2) { Receiver() }

    @Test
    fun retryOnlyReplacesADeadRendererAndRetiresOnlyUnusedStores() {
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.openUrl("", "https://example.test/")
            val row = core.sidebar().rows.single()
            fun profile() = MobileSites(UUID.randomUUID().toString(), testing = true)
            val first = profile()
            val erased = mutableListOf<MobileSites>()
            val pair = MobileComparison(row, Engine.Gecko, first, { erased.add(it) }, { now })
            fun stop(page: MobileTab) {
                page.started()
                page.committed("https://example.test/local", true)
                page.finished(true)
                page.failure = "Load failed"
                page.finished(false)
                // Navigation failures alone do not mean the driver has died.
                assertFalse(pair.canRetry(page))
                page.comparison!!.close()
                assertTrue(pair.canRetry(page))
            }
            val left = pair.pages[0]
            val right = pair.pages[1]
            pair.interrupt(1, ComparisonPause.SENSITIVE)
            stop(left)
            assertFalse(pair.retry(left, first))
            assertFalse(pair.retry(left, MobileSites(UUID.randomUUID().toString())))
            val second = profile()
            assertTrue(pair.retry(left, second))
            assertFalse(pair.retry(left, profile()))
            assertTrue(erased.isEmpty())
            assertSame(right, pair.pages[1])
            assertEquals(ComparisonPause.SENSITIVE, pair.reason)
            val third = profile()
            stop(right)
            assertTrue(pair.retry(right, third))
            assertEquals(listOf(first), erased)
            assertEquals(ComparisonPause.SENSITIVE, pair.reason)
            val fourth = profile()
            stop(pair.pages[1])
            assertTrue(pair.retry(pair.pages[1], fourth))
            assertEquals(listOf(first, third), erased)
            assertTrue(pair.pages.all { it.alive && it.url == start.url && it.muted })
            assertEquals(start, core.currentVisit(start.id))
            pair.close()
            pair.close()
            assertEquals(listOf(first, third, second, fourth), erased)
        }
    }

    private fun exercise(block: (MobileComparison) -> Unit) {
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
    ) {
        val q = receivers[i].queries.removeAt(0)
        val at =
            if (mapped == null) q.getJSONObject("at")
            else JSONObject().put("x", mapped.first).put("y", mapped.second)
        val id = q.getLong("id")
        val result =
            if (fail == null)
                """{"Ok":{"at":$at,"target":{"page":[1,2],"node":[3,4],"focus":[5,6],"within":$at,"offset":0}}}"""
            else """{"Err":"$fail"}"""
        pages[i].comparison!!.receive(receivers[i], """{"id":$id,"result":$result}""")
    }

    private inner class SwipeViews(private val pair: MobileComparison) {
        val context = org.robolectric.RuntimeEnvironment.getApplication()
        val native = List(2) { TestComparisonEngine() }
        val views =
            List(2) { i ->
                ComparisonView(context, pair, i, native[i]).apply {
                    fun exact(n: Int) = MeasureSpec.makeMeasureSpec(n, MeasureSpec.EXACTLY)
                    measure(exact((i + 1) * 200), exact(250))
                    layout(0, 0, (i + 1) * 200, 250)
                }
            }

        fun touch(action: Int, x: Float, y: Float, i: Int = 1) {
            val event = MotionEvent.obtain(1L, 5L, action, x, y, 0)
            try {
                views[i].dispatchTouchEvent(event)
            } finally {
                event.recycle()
            }
        }

        fun answer(mapped: Pair<Int, Int>? = null) {
            pair.reply(1)
            pair.reply(0, mapped = mapped)
        }

        fun close() = views.forEach { it.release() }
    }

    @Test
    fun aFingerHeldThroughARelayoutCannotClickTheNewDocument() = exercise { pair ->
        with(SwipeViews(pair)) {
            for (layout in listOf(true, false)) {
                touch(MotionEvent.ACTION_DOWN, 120f, 60f)
                assertTrue(views[1].pressing)
                pair.invalidate(0, layout)
                assertFalse(views[1].pressing)
                touch(MotionEvent.ACTION_UP, 120f, 60f)
            }
            assertTrue(receivers.all { it.queries.isEmpty() })
            assertTrue(native.all { it.touches.isEmpty() })
            close()
        }
    }

    @Test
    fun resizingWhileTheOtherPaneAnswersCannotReplayAnOldTap() = exercise { pair ->
        with(SwipeViews(pair)) {
            touch(MotionEvent.ACTION_DOWN, 120f, 60f)
            touch(MotionEvent.ACTION_UP, 120f, 60f)
            pair.reply(1)
            assertEquals(1, receivers[0].queries.size)

            val width = MeasureSpec.makeMeasureSpec(300, MeasureSpec.EXACTLY)
            val height = MeasureSpec.makeMeasureSpec(250, MeasureSpec.EXACTLY)
            views[0].measure(width, height)
            views[0].layout(0, 0, 300, 250)
            assertEquals(ComparisonPause.LAYOUT, pair.reason)
            assertTrue(native.all { it.touches.isEmpty() })

            pair.link(1)
            touch(MotionEvent.ACTION_DOWN, 120f, 60f)
            touch(MotionEvent.ACTION_UP, 120f, 60f)
            pair.reply(1)
            assertEquals(2, receivers[0].queries.size)
            pair.reply(0) // The old answer must not satisfy the new query.
            assertTrue(native.all { it.touches.isEmpty() })
            pair.reply(0)
            pair.reply(1)
            pair.reply(0)
            assertNull(pair.reason)
            native.forEach { child ->
                assertEquals(
                    listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP),
                    child.touches.map { it.first },
                )
            }
            assertTrue(receivers.all { it.queries.isEmpty() })
            close()
        }
    }

    @Test
    fun aFlickCanStartOnTheReleaseButNeverTurnsIntoAnUncheckedTap() = exercise { pair ->
        with(SwipeViews(pair)) {
            touch(MotionEvent.ACTION_DOWN, 168f, 100f)
            touch(MotionEvent.ACTION_UP, 40f, 105f)
            assertEquals("PanX", receivers[1].queries.single().getString("purpose"))
            pair.reply(1)
            pair.reply(0, "Control")
            assertEquals(ComparisonPause.CONTROL, pair.reason)
            assertTrue(native.all { it.touches.isEmpty() })
            pair.link(1)

            touch(MotionEvent.ACTION_DOWN, 168f, 100f)
            touch(MotionEvent.ACTION_UP, 40f, 105f)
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
            assertTrue(
                native.all {
                    it.touches.takeLast(4).map { e -> e.first } ==
                        listOf(
                            MotionEvent.ACTION_DOWN,
                            MotionEvent.ACTION_MOVE,
                            MotionEvent.ACTION_MOVE,
                            MotionEvent.ACTION_UP,
                        )
                }
            )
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
            touch(MotionEvent.ACTION_DOWN, 168f, 130f)
            touch(MotionEvent.ACTION_UP, 164f, -12f)
            assertEquals(ComparisonPause.LAYOUT, pair.reason)
            assertTrue(native.all { it.touches.size == 4 })
            close()
        }
    }

    @Test
    fun aSwipeUnderSlopInTheNarrowerPaneCancelsBeforeEitherRelease() = exercise { pair ->
        with(SwipeViews(pair)) {
            val slop = android.view.ViewConfiguration.get(context).scaledTouchSlop
            touch(MotionEvent.ACTION_DOWN, 20f, 100f)
            touch(MotionEvent.ACTION_UP, 20f + slop * 1.5f, 100f)
            answer()
            assertEquals(ComparisonPause.INTERRUPTED, pair.reason)
            assertTrue(native.all { it.touches.last().first == MotionEvent.ACTION_CANCEL })
            assertTrue(native.all { it.touches.none { e -> e.first == MotionEvent.ACTION_UP } })
            close()
        }
    }

    @Test
    fun aSliderDragStillNeedsAllThreeChecks() = exercise { pair ->
        with(SwipeViews(pair)) {
            touch(MotionEvent.ACTION_DOWN, 190f, 100f)
            touch(MotionEvent.ACTION_MOVE, 60f, 105f)
            touch(MotionEvent.ACTION_UP, 60f, 105f)
            pair.reply(1, "Control")
            for (purpose in listOf("Press", "Drag", "Release")) {
                assertEquals(purpose, receivers[1].queries.single().getString("purpose"))
                answer()
            }
            assertNull(pair.reason)
            assertTrue(native.all { it.touches.size == 3 })
            assertTrue(receivers.all { it.queries.isEmpty() })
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
                assertEquals(3, measure.getJSONObject("expected").getJSONArray("node").getInt(0))
                pair.reply(1)
                assertEquals("Align$axis", receivers[0].queries.single().getString("purpose"))
                pair.reply(0)
                assertNull(pair.reason)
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
            answer()
            answer()
            now += 700
            pair.tick()
            assertTrue(receivers.all { it.queries.isEmpty() })

            touch(MotionEvent.ACTION_DOWN, 120f, 60f)
            touch(MotionEvent.ACTION_MOVE, 121f, 60f)
            assertTrue(receivers.all { it.queries.isEmpty() })
            touch(MotionEvent.ACTION_UP, 121f, 60f)
            answer()
            answer()
            now += 700
            pair.tick()
            assertTrue(receivers.all { it.queries.isEmpty() })

            // Cancellation mid-swipe cancels both children and never aligns.
            touch(MotionEvent.ACTION_DOWN, 80f, 50f)
            touch(MotionEvent.ACTION_MOVE, 80f, 220f)
            answer()
            touch(MotionEvent.ACTION_CANCEL, 80f, 220f)
            assertEquals(ComparisonPause.INTERRUPTED, pair.reason)
            assertTrue(native.all { it.touches.last().first == MotionEvent.ACTION_CANCEL })
            assertFalse(views[1].pressing)
            now += 700
            pair.tick()
            assertTrue(receivers.all { it.queries.isEmpty() })
            pair.link(1)
            assertFalse(
                views[1].deliver(ComparisonStep(1, ComparisonAction.RELEASE, 0.2, 0.88, 0, 0, null))
            )
            now += 700
            pair.tick()
            assertTrue(receivers.all { it.queries.isEmpty() })

            // A tap after a cancelled swipe also produces no alignment.
            touch(MotionEvent.ACTION_DOWN, 80f, 50f)
            touch(MotionEvent.ACTION_UP, 80f, 50f)
            answer()
            answer()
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
    fun queuedControlDragsNeedBothChecksAtEveryPoint() = exercise { pair ->
        val sequence =
            listOf(ComparisonAction.PRESS, ComparisonAction.MOVE, ComparisonAction.RELEASE)
        pair.gesture(0, ComparisonAction.PRESS)
        assertTrue(receivers.all { it.queries.isEmpty() })
        sequence.forEach { pair.gesture(1, it) }
        assertEquals(1, receivers[1].queries.size)
        sequence.indices.forEach { i ->
            pair.reply(1)
            assertEquals(i, receivers[1].actions.size)
            pair.reply(0)
        }
        assertTrue(receivers.all { it.actions == sequence })
        now += 700
        pair.tick()
        assertTrue(receivers.all { it.queries.isEmpty() })
        pair.link(0)
        pair.gesture(0, ComparisonAction.TAB)
        pair.reply(0)
        pair.reply(1)
        assertTrue(receivers.all { it.actions.last() == ComparisonAction.TAB })
    }

    @Test
    fun aMismatchBeforePressNeverSilentlyLetsOneClickThrough() = exercise { pair ->
        pair.gesture(1, ComparisonAction.MOVE, 0.4, 0.7)
        pair.gesture(1, ComparisonAction.PRESS)
        pair.reply(1)
        pair.reply(0, "Control")
        assertEquals(ComparisonPause.CONTROL, pair.reason)
        val point = requireNotNull(pair.mismatchPoint)
        assertEquals(.4, point.x, .0001)
        assertEquals(.7, point.y, .0001)
        pair.chooseLeader(0)
        assertEquals(ComparisonPause.CONTROL, pair.reason)
        assertEquals(1, pair.leader)
        assertFalse(pair.separate)
        pair.gesture(1, ComparisonAction.PRESS)
        assertTrue(receivers.all { it.actions.isEmpty() && it.queries.isEmpty() })
        pair.useSeparately()
        assertNull(pair.mismatchPoint)
        assertTrue(pair.separate)
        pair.chooseLeader(0)
        assertTrue(pair.separate)
        assertEquals(1, pair.leader)
        pair.pages[1].userInput()
        pair.pages[1].committed("https://example.test/other", true)
        pair.link(0)
        assertTrue(pair.separate)
        assertFalse(pair.ready)
    }

    @Test
    fun navigationOrResizeCancelsBothViewsDuringAnActiveGesture() = exercise { pair ->
        pair.gesture(1, ComparisonAction.PRESS)
        pair.reply(1)
        pair.reply(0)
        pair.gesture(1, ComparisonAction.RELEASE)
        pair.reply(1)
        pair.invalidate(0, true)
        pair.reply(0)
        assertEquals(ComparisonPause.LAYOUT, pair.reason)
        assertTrue(
            receivers.all { it.actions == listOf(ComparisonAction.PRESS) && it.cancelCount > 0 }
        )
        pair.link(1)
        pair.pages[0].committed("https://example.test/other", true, true)
        pair.checkAddresses()
        assertEquals(ComparisonPause.PAGE, pair.reason)
        pair.pages[1].committed("https://example.test/other", true, true)
        pair.link(1)
        assertNull(pair.reason)
        pair.pages[1].userInput()
        pair.gesture(1, ComparisonAction.PRESS)
        pair.reply(1, "Sensitive")
        assertEquals(ComparisonPause.SENSITIVE, pair.reason)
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
            answer()
            answer()
            assertTrue(
                native.all {
                    it.touches.map { e -> e.first } ==
                        listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP)
                }
            )
            pair.chooseLeader(0)
            assertEquals(0, pair.leader)

            // Sample insertion in flight cannot be silently cleared by switching leaders.
            pair.toggleField()
            touch(MotionEvent.ACTION_DOWN, 80f, 60f, i = 0)
            touch(MotionEvent.ACTION_UP, 80f, 60f, i = 0)
            pair.reply(0)
            pair.reply(1)
            // Both panes now have InsertSample queries pending.
            pair.reply(0)
            pair.chooseLeader(1)
            assertEquals(0, pair.leader)
            assertNull(pair.reason)
            pair.reply(1, "Sensitive")
            assertEquals(ComparisonPause.SENSITIVE, pair.reason)
            assertEquals(0, pair.leader)
            close()
        }
    }

    @Test
    fun multiTouchInterruptsLinkedSwipeAndCancelsSampleChoiceWithoutDelivery() = exercise { pair ->
        with(SwipeViews(pair)) {
            val pointerDown =
                MotionEvent.ACTION_POINTER_DOWN or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)
            // Second finger mid-swipe pauses linked input and cancels both children.
            touch(MotionEvent.ACTION_DOWN, 80f, 50f)
            touch(MotionEvent.ACTION_MOVE, 80f, 190f)
            answer()
            val pinch = twoFingerEvent(pointerDown, 80f, 190f, 180f, 190f)
            try {
                views[1].dispatchTouchEvent(pinch)
            } finally {
                pinch.recycle()
            }
            assertEquals(ComparisonPause.INTERRUPTED, pair.reason)
            assertFalse(views.any { it.pressing })
            assertTrue(native.all { it.touches.last().first == MotionEvent.ACTION_CANCEL })
            touch(MotionEvent.ACTION_UP, 80f, 190f)
            assertTrue(native.all { it.touches.none { e -> e.first == MotionEvent.ACTION_UP } })

            // Multi-touch during sample field selection cancels choice without querying or
            // clicking.
            pair.link(1)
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
