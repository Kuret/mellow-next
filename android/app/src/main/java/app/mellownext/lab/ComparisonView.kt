package app.mellownext.lab

import android.content.Context
import android.os.Build
import android.os.SystemClock
import android.view.*
import android.widget.FrameLayout
import app.mellownext.core.ComparisonAction as Act
import app.mellownext.core.ComparisonPause
import app.mellownext.core.ComparisonStep
import kotlin.math.*

/** Only checked actions reach the child. Never re-inject them into the Activity. */
@android.annotation.SuppressLint(
    "ViewConstructor"
) // Requires a live pair. Compose creates this view directly.
internal class ComparisonView(
    context: Context,
    private val pair: MobileComparison,
    private val pane: Int,
    private val driver: NativePage,
) : FrameLayout(context), ComparisonOutput {
    private val page = pair.pages[pane]
    private val child = driver.attach(context)
    private var start: Long? = null
    private var startX = 0f
    private var startY = 0f
    private var downX = 0.0
    private var downY = 0.0
    private var moved = false
    private var touching = false
    private var picking: Any? = null
    private val slop = ViewConfiguration.get(context).scaledTouchSlop
    private val blocked
        get() =
            pair.closed || pair.pages[pane] !== page || pair.confirming || pair.inspection != null

    override fun region(window: Window) =
        if (child.parent === this && child.width == width && child.height == height)
            child.paneBounds(window)
        else null

    override val hasKeyFocus
        get() = hasFocus()

    override fun takeKeyFocus() {
        child.requestFocus()
    }

    override val pressing
        get() = touching || picking != null || start != null

    private val leading
        get() = pair.leader == pane && pair.reason == null

    init {
        (child.parent as? ViewGroup)?.removeView(child)
        addView(child, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        importantForAutofill = IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
        pair.attach(pane, this)
    }

    fun release() {
        pair.detach(pane, this)
        if (child.parent === this) {
            removeView(child)
            driver.release(child)
        }
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        if (pair.pages[pane] === page && oldw > 0 && oldh > 0 && (w != oldw || h != oldh))
            pair.invalidate(pane, true)
    }

    private fun MotionEvent.submit(act: Act, dx: Short = 0, dy: Short = 0) {
        if (width <= 0 || height <= 0 || x !in 0f..width.toFloat() || y !in 0f..height.toFloat()) {
            pair.interrupt(pane, ComparisonPause.LAYOUT)
            return
        }
        pair.gesture(pane, act, x.toDouble() / width, y.toDouble() / height, dx, dy)
    }

    // Consume this entire tap, including an aborted drag or multi-touch
    // gesture. Never turn its release into a regular press on the page.
    private fun choosing(event: MotionEvent): Boolean {
        val action = event.actionMasked
        if (action == MotionEvent.ACTION_DOWN) {
            picking = if (leading && !blocked) pair.fieldChoice else null
            if (picking == null) return false
            startX = event.x
            startY = event.y
            parent?.requestDisallowInterceptTouchEvent(true)
        }
        val ticket = picking ?: return false
        val valid =
            ticket === pair.fieldChoice &&
                leading &&
                !blocked &&
                event.pointerCount == 1 &&
                event.flags and MotionEvent.FLAG_WINDOW_IS_OBSCURED == 0 &&
                (Build.VERSION.SDK_INT < 29 ||
                    event.flags and MotionEvent.FLAG_WINDOW_IS_PARTIALLY_OBSCURED == 0) &&
                event.buttonState and MotionEvent.BUTTON_PRIMARY.inv() == 0 &&
                action != MotionEvent.ACTION_CANCEL &&
                event.eventTime - event.downTime < ViewConfiguration.getLongPressTimeout() &&
                startX >= 0f &&
                startX < width &&
                startY >= 0f &&
                startY < height &&
                hypot(event.x - startX, event.y - startY) <= slop &&
                (0 until event.historySize).none {
                    hypot(event.getHistoricalX(it) - startX, event.getHistoricalY(it) - startY) >
                        slop
                }
        if (!valid && ticket === pair.fieldChoice) pair.toggleField()
        if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
            picking = null
            parent?.requestDisallowInterceptTouchEvent(false)
            if (valid)
                pair.sample(pane, ticket, startX.toDouble() / width, startY.toDouble() / height)
        }
        return true
    }

    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        if (choosing(event) || blocked || pair.fieldChoice != null) return true
        if (pair.separate) return super.dispatchTouchEvent(event)
        if (!leading) return true
        if (
            event.pointerCount != 1 ||
                event.flags and MotionEvent.FLAG_WINDOW_IS_OBSCURED != 0 ||
                event.buttonState and
                    (MotionEvent.BUTTON_SECONDARY or MotionEvent.BUTTON_TERTIARY) != 0
        ) {
            pair.interrupt(pane)
            return true
        }
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                touching = pair.ready
                if (touching) {
                    parent?.requestDisallowInterceptTouchEvent(true)
                    event.submit(Act.PRESS)
                }
            }
            MotionEvent.ACTION_MOVE -> if (touching) event.submit(Act.MOVE)
            MotionEvent.ACTION_UP -> {
                if (touching) event.submit(Act.RELEASE)
                touching = false
                parent?.requestDisallowInterceptTouchEvent(false)
            }
            MotionEvent.ACTION_CANCEL -> if (touching) pair.interrupt(pane)
            else -> pair.interrupt(pane)
        }
        return true
    }

    override fun dispatchGenericMotionEvent(event: MotionEvent): Boolean {
        if (blocked || pair.fieldChoice != null) return true
        if (pair.separate) return super.dispatchGenericMotionEvent(event)
        if (!leading) return true
        when (event.actionMasked) {
            MotionEvent.ACTION_HOVER_MOVE -> event.submit(Act.MOVE)
            MotionEvent.ACTION_SCROLL -> {
                fun delta(axis: Int) =
                    (120f * event.getAxisValue(axis)).coerceIn(-32000f, 32000f).toInt().toShort()
                val dx = delta(MotionEvent.AXIS_HSCROLL)
                val dy = delta(MotionEvent.AXIS_VSCROLL)
                if (dx.toInt() != 0 || dy.toInt() != 0) event.submit(Act.WHEEL, dx, dy)
            }
        }
        return true
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.keyCode in systemKeys) return false
        if (blocked) return true
        if (pair.historyShortcut(event)) return true
        if (pair.separate) return super.dispatchKeyEvent(event)
        // AndroidView can receive hardware keys before the Activity shortcut handler.
        if (pair.leaderShortcut(event) || KeyEvent.isModifierKey(event.keyCode)) return true
        if (pair.fieldChoice != null || !leading || event.action != KeyEvent.ACTION_DOWN)
            return true
        val action =
            when {
                event.keyCode == KeyEvent.KEYCODE_TAB &&
                    event.hasModifiers(KeyEvent.META_SHIFT_ON) -> Act.BACK_TAB
                event.hasNoModifiers() ->
                    keys.entries.firstOrNull { it.value == event.keyCode }?.key
                else -> null
            }
        if (action == null) pair.interrupt(pane, ComparisonPause.SENSITIVE)
        else pair.gesture(pane, action)
        return true
    }

    override fun cancel() {
        if (touching || picking != null) parent?.requestDisallowInterceptTouchEvent(false)
        picking = null
        touching = false
        moved = false
        downX = 0.0
        downY = 0.0
        val down = start ?: return
        start = null
        touch(MotionEvent.ACTION_CANCEL, startX, startY, down)
    }

    private fun touch(action: Int, x: Float, y: Float, down: Long? = start): Boolean {
        val now = SystemClock.uptimeMillis()
        val event = MotionEvent.obtain(down ?: now, now, action, x, y, 0)
        event.source = InputDevice.SOURCE_TOUCHSCREEN
        return try {
            child.dispatchTouchEvent(event)
        } finally {
            event.recycle()
        }
    }

    private fun mouse(action: Int, x: Float, y: Float, step: ComparisonStep) {
        val now = SystemClock.uptimeMillis()
        val pointer =
            MotionEvent.PointerProperties().apply {
                id = 0
                toolType = MotionEvent.TOOL_TYPE_MOUSE
            }
        val coords =
            MotionEvent.PointerCoords().apply {
                this.x = x
                this.y = y
                if (action == MotionEvent.ACTION_SCROLL) {
                    setAxisValue(MotionEvent.AXIS_VSCROLL, step.dy / 120f)
                    setAxisValue(MotionEvent.AXIS_HSCROLL, step.dx / 120f)
                }
            }
        val event =
            MotionEvent.obtain(
                now,
                now,
                action,
                1,
                arrayOf(pointer),
                arrayOf(coords),
                0,
                0,
                1f,
                1f,
                0,
                0,
                InputDevice.SOURCE_MOUSE,
                0,
            )
        try {
            child.dispatchGenericMotionEvent(event)
        } finally {
            event.recycle()
        }
    }

    override fun deliver(step: ComparisonStep): Boolean {
        if (blocked || child.parent !== this || width <= 0 || height <= 0 || step.pane != pane)
            return false
        if (step.action == Act.CANCEL) {
            cancel()
            return true
        }
        if (!step.x.isFinite() || !step.y.isFinite()) return false
        val nx = step.x.coerceIn(0.0, 1.0)
        val ny = step.y.coerceIn(0.0, 1.0)
        val x = (nx * width).toFloat().coerceIn(0f, width - 1f)
        val y = (ny * height).toFloat().coerceIn(0f, height - 1f)
        when (step.action) {
            Act.PRESS -> {
                if (start != null) return false
                val down = SystemClock.uptimeMillis()
                startX = x
                startY = y
                downX = nx
                downY = ny
                moved = false
                start = down
                if (!touch(MotionEvent.ACTION_DOWN, x, y, down)) {
                    if (start == down) {
                        start = null
                        moved = false
                        downX = 0.0
                        downY = 0.0
                    }
                    return false
                }
                return true
            }
            Act.RELEASE -> {
                val down = start ?: return false
                val swiped = moved
                val originX = downX
                val originY = downY
                val horizontal = abs(x - startX) > abs(y - startY)
                touch(MotionEvent.ACTION_UP, x, y, down)
                if (start != down) return true
                start = null
                moved = false
                downX = 0.0
                downY = 0.0
                if (swiped && leading) pair.afterSwipe(pane, originX, originY, horizontal)
            }
            Act.MOVE ->
                if (start != null) {
                    moved = moved || hypot(x - startX, y - startY) > slop
                    touch(MotionEvent.ACTION_MOVE, x, y)
                } else mouse(MotionEvent.ACTION_HOVER_MOVE, x, y, step)
            Act.WHEEL -> mouse(MotionEvent.ACTION_SCROLL, x, y, step)
            Act.INSPECT -> return false
            else -> {
                val key = keys[step.action] ?: return false
                val meta = if (step.action == Act.BACK_TAB) KeyEvent.META_SHIFT_ON else 0
                val now = SystemClock.uptimeMillis()
                for (action in listOf(KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP)) child
                    .dispatchKeyEvent(KeyEvent(now, now, action, key, 0, meta))
            }
        }
        return true
    }

    private companion object {
        val systemKeys =
            setOf(
                KeyEvent.KEYCODE_BACK,
                KeyEvent.KEYCODE_VOLUME_UP,
                KeyEvent.KEYCODE_VOLUME_DOWN,
                KeyEvent.KEYCODE_VOLUME_MUTE,
                KeyEvent.KEYCODE_ESCAPE,
            )
        val keys =
            mapOf(
                Act.TAB to KeyEvent.KEYCODE_TAB,
                Act.BACK_TAB to KeyEvent.KEYCODE_TAB,
                Act.LEFT to KeyEvent.KEYCODE_DPAD_LEFT,
                Act.RIGHT to KeyEvent.KEYCODE_DPAD_RIGHT,
                Act.UP to KeyEvent.KEYCODE_DPAD_UP,
                Act.DOWN to KeyEvent.KEYCODE_DPAD_DOWN,
                Act.HOME to KeyEvent.KEYCODE_MOVE_HOME,
                Act.END to KeyEvent.KEYCODE_MOVE_END,
            )
    }
}
