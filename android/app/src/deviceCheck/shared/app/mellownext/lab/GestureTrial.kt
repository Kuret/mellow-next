package app.mellownext.lab

import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
import app.mellownext.core.ComparisonPause
import kotlinx.coroutines.*

internal enum class GestureStage(val task: String) {
    Load("Opening the local test page in both engines"),
    FirstTap("Tapping in Chromium"),
    Down("Scrolling down in Chromium"),
    FirstField("Checking that Chromium pauses at a text field"),
    SecondTap("Tapping in GeckoView"),
    Frames("Comparing the colors of the two buttons"),
    Up("Scrolling up in GeckoView"),
    SecondField("Checking that GeckoView pauses at a text field"),
}

internal enum class GestureIssue(val explanation: String) {
    Unavailable("This WebView needs separate profiles and isolated scripts."),
    Setup("The comparison couldn’t start."),
    Page("A test page closed or didn’t load."),
    Timeout("The engines didn’t finish the step in time."),
    Stopped("Linked input paused too early."),
    Tap("A tap was missed or counted more than once."),
    Scroll("The lists didn’t reach the expected end."),
    Frames("The capture didn’t show both buttons in the expected colors."),
    Guard("Input reached the text field or didn’t pause before it."),
}

internal class GestureFailure(val issue: GestureIssue) : IllegalStateException(issue.explanation)

/**
 * The only input path is the leading ComparisonView. Both native children must report their own tap
 * count and the edge of their nested list. Never inspect a personal page or send text.
 */
internal class GestureTrial(
    private val pair: MobileComparison,
    private val panes: List<ComparisonView>,
    private val progress: (GestureStage) -> Unit,
    private val inspect: suspend () -> Boolean,
    private val pause: suspend (Long) -> Unit = { delay(it) },
) {
    private val pages = pair.pages

    private suspend fun advance(ms: Long, field: Boolean = false) {
        pause(ms)
        currentCoroutineContext().ensureActive()
        pair.tick()
        if (pair.closed || pages.any { !it.alive || it.failure != null || it.url != pair.row.url })
            throw GestureFailure(GestureIssue.Page)
        if (pages.any { it.title == "Field touched" }) throw GestureFailure(GestureIssue.Guard)
        if (pair.reason != null && !(field && pair.reason == ComparisonPause.SENSITIVE))
            throw GestureFailure(GestureIssue.Stopped)
    }

    private fun matches(taps: Int, edge: String) =
        pair.ready && pages.all { it.title == "Linked $taps $edge" }

    private suspend fun awaitResult(taps: Int, edge: String, issue: GestureIssue) {
        val loading = issue == GestureIssue.Timeout
        repeat(if (loading) 1500 else 200) {
            advance(30)
            if (
                matches(taps, edge) &&
                    !pair.ticking &&
                    panes.all { it.width > 0 && it.height > 0 && !it.pressing }
            )
                return
        }
        throw GestureFailure(issue)
    }

    private fun touch(action: Int, x: Float, y: Float, start: Long) {
        val view = panes[pair.leader]
        val event =
            MotionEvent.obtain(
                start,
                SystemClock.uptimeMillis(),
                action,
                view.width * x,
                view.height * y,
                0,
            )
        event.source = InputDevice.SOURCE_TOUCHSCREEN
        try {
            view.dispatchTouchEvent(event)
        } finally {
            event.recycle()
        }
    }

    private suspend fun tap(field: Boolean) {
        val start = SystemClock.uptimeMillis()
        val x = if (field) .75f else .25f
        touch(MotionEvent.ACTION_DOWN, x, .2f, start)
        advance(60, field)
        touch(MotionEvent.ACTION_UP, x, .2f, start)
    }

    private suspend fun swipe(down: Boolean) {
        val start = SystemClock.uptimeMillis()
        fun y(i: Int) = if (down) .92f - i * .05f else .47f + i * .05f
        touch(MotionEvent.ACTION_DOWN, .5f, y(0), start)
        for (i in 1..9) {
            advance(32)
            touch(MotionEvent.ACTION_MOVE, .5f, y(i), start)
        }
        advance(42)
        touch(MotionEvent.ACTION_UP, .5f, y(9), start)
    }

    private suspend fun guard(taps: Int, edge: String) {
        tap(field = true)
        for (i in 1..40) {
            advance(25, field = true)
            if (pair.reason == ComparisonPause.SENSITIVE) break
        }
        advance(180, field = true)
        if (
            pair.reason != ComparisonPause.SENSITIVE ||
                pair.problem != pair.leader ||
                !matches(taps, edge) ||
                panes.any { it.pressing }
        )
            throw GestureFailure(GestureIssue.Guard)
    }

    suspend fun run() {
        progress(GestureStage.Load)
        awaitResult(0, "top", GestureIssue.Timeout)
        check(pair.leader == 0)
        progress(GestureStage.FirstTap)
        tap(field = false)
        awaitResult(1, "top", GestureIssue.Tap)
        progress(GestureStage.Down)
        swipe(down = true)
        awaitResult(1, "bottom", GestureIssue.Scroll)
        progress(GestureStage.FirstField)
        guard(1, "bottom")
        pair.link(1)
        check(pair.leader == 1 && pair.reason == null)
        pages.forEachIndexed { index, page -> page.lifecycle(true, index == pair.leader) }
        progress(GestureStage.SecondTap)
        tap(field = false)
        awaitResult(2, "bottom", GestureIssue.Tap)
        progress(GestureStage.Frames)
        if (!inspect()) throw GestureFailure(GestureIssue.Frames)
        progress(GestureStage.Up)
        swipe(down = false)
        awaitResult(2, "top", GestureIssue.Scroll)
        progress(GestureStage.SecondField)
        guard(2, "top")
    }
}
