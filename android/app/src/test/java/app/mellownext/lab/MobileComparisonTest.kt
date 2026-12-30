package app.mellownext.lab

import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View.MeasureSpec
import app.mellownext.core.*
import java.util.UUID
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
    fun onlyAGuardedPairCanFreezeWhileTheUnderlyingInputRemainsUntouched() = exercise { pair ->
        pair.inspect()
        val attempt = requireNotNull(pair.inspection)
        assertEquals(1, attempt.leader)
        pair.chooseLeader(0)
        pair.useSeparately()
        pair.requestRestart()
        pair.gesture(1, ComparisonAction.PRESS)
        pair.afterSwipe(1, .2, .5, false)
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

    private fun MobileComparison.reply(i: Int, fail: String? = null) {
        val q = receivers[i].queries.removeAt(0)
        val at = q.getJSONObject("at")
        val id = q.getLong("id")
        val result =
            if (fail == null)
                """{"Ok":{"at":$at,"target":{"page":[1,2],"node":[3,4],"focus":[5,6],"within":$at,"offset":0}}}"""
            else """{"Err":"$fail"}"""
        pages[i].comparison!!.receive(receivers[i], """{"id":$id,"result":$result}""")
    }

    @Test
    fun queuedGesturesNeedBothChecksAndASwipeGetsAProportionalCorrection() = exercise { pair ->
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
        pair.afterSwipe(1, 0.2, 0.3, false)
        now += 700
        pair.tick()
        assertEquals("AlignY", receivers[1].queries.single().getString("purpose"))
        pair.reply(1)
        pair.reply(0)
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
}
