package app.mellownext.lab

import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
import androidx.compose.ui.unit.IntSize
import app.mellownext.core.ComparisonPause
import kotlin.math.abs
import kotlinx.coroutines.*

internal enum class GestureStage(val task: String) {
    Load("Opening the local test page in both engines"),
    FirstTap("Tapping in Chromium"),
    Viewport("Resizing both panes and checking the page size"),
    Down("Scrolling down in Chromium"),
    FirstField("Checking that Chromium pauses at a text field"),
    SecondTap("Tapping in GeckoView"),
    Frames("Comparing the button and field colors"),
    Up("Scrolling up in GeckoView"),
    SecondField("Checking that GeckoView pauses at a text field"),
    Toggle("Checking that the engines pause at buttons with different pressed states"),
    Sample("Inserting “Café 42” once in each empty text field"),
}

internal enum class GestureIssue(val explanation: String) {
    Unavailable("This WebView needs separate profiles and isolated scripts."),
    Setup("The comparison couldn’t start."),
    Page("A test page closed or didn’t load."),
    Timeout("The engines didn’t finish the step in time."),
    Stopped("Linked input paused too early."),
    Tap("A tap was missed or counted more than once."),
    Viewport("A page didn’t report its size after the panes changed height."),
    Scroll("The lists didn’t reach the expected end."),
    Frames("The capture didn’t show the expected button and field colors."),
    Guard("Input reached the text field or didn’t pause before it."),
    Toggle("The engines didn’t pause before a tap on buttons with different pressed states."),
    Sample("One or both engines didn’t insert “Café 42” exactly once."),
}

internal class GestureFailure(val issue: GestureIssue) : IllegalStateException(issue.explanation)

/**
 * The only input path is the leading ComparisonView. Both native children must report their own tap
 * count and the edge of their nested list. Only the local page receives the fixed sample.
 */
internal class GestureTrial(
    private val pair: MobileComparison,
    private val panes: List<ComparisonView>,
    private val progress: (GestureStage) -> Unit,
    private val inspect: suspend () -> Boolean,
    private val resize: (Int?) -> Unit,
    private val pause: suspend (Long) -> Unit = { delay(it) },
) {
    private val pages = pair.pages

    private suspend fun advance(ms: Long, expected: ComparisonPause? = null) {
        pause(ms)
        currentCoroutineContext().ensureActive()
        pair.tick()
        if (pair.closed || pages.any { !it.alive || it.failure != null || it.url != pair.row.url })
            throw GestureFailure(GestureIssue.Page)
        if (pages.any { it.title == "Field touched" }) throw GestureFailure(GestureIssue.Guard)
        if (pages.any { it.title == "Button touched" }) throw GestureFailure(GestureIssue.Toggle)
        if (pages.any { it.title == "Wrong sample" }) throw GestureFailure(GestureIssue.Sample)
        if (pair.reason != null && pair.reason != expected)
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

    // The test page uses a device-width viewport. Each engine can report
    // a different CSS size. Compare it only to its own earlier measurement.
    private suspend fun dimensions(height: Int, accept: (Int, IntSize) -> Boolean): List<IntSize> {
        val channels = pages.map { checkNotNull(it.comparison) }
        repeat(24) {
            advance(60)
            if (panes.all { it.height == height }) {
                channels.forEach { channel ->
                    channel.layoutChanged()
                    channel.measure()
                }
                for (tick in 1..6) {
                    advance(40)
                    if (channels.all { it.viewport != null }) break
                }
                val sizes = channels.mapNotNull { it.viewport }
                if (sizes.size == channels.size && sizes.indices.all { i -> accept(i, sizes[i]) })
                    return sizes
            }
        }
        throw GestureFailure(GestureIssue.Viewport)
    }

    private suspend fun checkViewports() {
        val full = panes.first().height
        val short = full * 2 / 3
        val original = dimensions(full) { _, _ -> true }
        try {
            resize(short)
            dimensions(short) { i, size ->
                size.height < original[i].height && abs(size.width - original[i].width) <= 1
            }
        } finally {
            resize(null)
        }
        dimensions(full) { i, size ->
            abs(size.height - original[i].height) <= 1 && abs(size.width - original[i].width) <= 1
        }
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

    private suspend fun tap(
        expected: ComparisonPause? = null,
        field: Boolean = expected == ComparisonPause.SENSITIVE,
    ) {
        val start = SystemClock.uptimeMillis()
        val x = if (field) .75f else .25f
        touch(MotionEvent.ACTION_DOWN, x, .2f, start)
        advance(60, expected)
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

    private suspend fun guard(taps: Int, edge: String, toggle: Boolean = false) {
        val expected = if (toggle) ComparisonPause.CONTROL else ComparisonPause.SENSITIVE
        val pane = if (toggle) 1 - pair.leader else pair.leader
        tap(expected)
        for (i in 1..40) {
            advance(25, expected)
            if (pair.reason == expected) break
        }
        advance(180, expected)
        if (
            pair.reason != expected ||
                pair.problem != pane ||
                !matches(taps, edge) ||
                panes.any { it.pressing }
        )
            throw GestureFailure(if (toggle) GestureIssue.Toggle else GestureIssue.Guard)
    }

    suspend fun run() {
        progress(GestureStage.Load)
        awaitResult(0, "top", GestureIssue.Timeout)
        check(pair.leader == 0)
        progress(GestureStage.FirstTap)
        tap()
        awaitResult(1, "top", GestureIssue.Tap)
        progress(GestureStage.Viewport)
        checkViewports()
        progress(GestureStage.Down)
        swipe(down = true)
        awaitResult(1, "bottom", GestureIssue.Scroll)
        progress(GestureStage.FirstField)
        guard(1, "bottom")
        pair.link(1)
        check(pair.leader == 1 && pair.reason == null)
        pages.forEachIndexed { index, page -> page.lifecycle(true, index == pair.leader) }
        progress(GestureStage.SecondTap)
        tap()
        awaitResult(2, "bottom", GestureIssue.Tap)
        progress(GestureStage.Frames)
        if (!inspect()) throw GestureFailure(GestureIssue.Frames)
        progress(GestureStage.Up)
        swipe(down = false)
        awaitResult(2, "top", GestureIssue.Scroll)
        progress(GestureStage.SecondField)
        guard(2, "top")
        progress(GestureStage.Toggle)
        pair.link(1)
        check(pair.leader == 1 && pair.reason == null)
        guard(2, "top", toggle = true)
        progress(GestureStage.Sample)
        pair.link(0)
        pages.forEachIndexed { index, page -> page.lifecycle(true, index == pair.leader) }
        pair.toggleField()
        if (pair.fieldChoice == null) throw GestureFailure(GestureIssue.Sample)
        tap(field = true)
        repeat(200) {
            advance(30)
            if (
                pair.fieldChoice == null &&
                    !pair.ticking &&
                    pages.all { it.title == "Sample inserted" }
            )
                return
        }
        throw GestureFailure(GestureIssue.Sample)
    }
}
