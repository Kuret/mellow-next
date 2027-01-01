package app.mellownext.lab

import android.content.Context
import android.graphics.PointF
import android.os.Build
import android.os.SystemClock
import android.view.*
import android.widget.FrameLayout
import app.mellownext.core.ComparisonAction as Act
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
    private var sliding = false
    private var pending: PointF? = null
    private val hold = Runnable { pressPending() }
    private var touching = false
    private var picking: Any? = null
    private var directDown: Long? = null
    private var directX = 0f
    private var directY = 0f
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

    override fun mayTakeFocus(allowed: Boolean) {
        descendantFocusability = if (allowed) FOCUS_AFTER_DESCENDANTS else FOCUS_BLOCK_DESCENDANTS
        if (!allowed && hasFocus()) child.clearFocus()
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
            pair.relayout(pane)
    }

    private fun MotionEvent.submit(act: Act, dx: Short = 0, dy: Short = 0) {
        val nx = x.toDouble() / width
        val ny = y.toDouble() / height
        // Crossing the divider can finish a scroll. Never clamp a control hit
        // to an unrelated element at the edge.
        val captured = sliding && (act == Act.MOVE || act == Act.RELEASE)
        if (
            !nx.isFinite() || !ny.isFinite() || (!captured && (nx !in 0.0..1.0 || ny !in 0.0..1.0))
        ) {
            pair.abandon(pane)
            return
        }
        pair.gesture(pane, act, nx.coerceIn(0.0, 1.0), ny.coerceIn(0.0, 1.0), dx, dy)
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

    private fun takePending(): PointF? {
        val point = pending ?: return null
        pending = null
        removeCallbacks(hold)
        return point
    }

    private fun pressPending() {
        val at = takePending() ?: return
        if (!touching || !leading || blocked || !pair.usable(pane)) {
            cancel()
            return
        }
        pair.gesture(pane, Act.PRESS, at.x.toDouble() / width, at.y.toDouble() / height)
    }

    // Decide between a strict tap and a checked scroll before either page receives
    // ACTION_DOWN. Keep the first meaningful motion even if Android batched it
    // with a reversal, or the finger came up before the two pages answered.
    private fun MotionEvent.advance(release: Boolean) {
        val at = pending
        if (at != null) {
            for (index in 0..historySize) {
                val px = if (index == historySize) x else getHistoricalX(index)
                val py = if (index == historySize) y else getHistoricalY(index)
                if (px !in 0f..width.toFloat() || py !in 0f..height.toFloat()) {
                    pair.abandon(pane)
                    return
                }
                val dx = px - at.x
                val dy = py - at.y
                if (hypot(dx, dy) <= slop) continue
                takePending()
                pair.beginSwipe(
                    pane,
                    at.x.toDouble() / width,
                    at.y.toDouble() / height,
                    px.toDouble() / width,
                    py.toDouble() / height,
                    abs(dx) > abs(dy),
                )
                if (!release && index == historySize) return
                break
            }
            if (pending != null) {
                if (!release) return
                pressPending()
            }
        }
        if (touching) submit(if (release) Act.RELEASE else Act.MOVE)
    }

    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        if (choosing(event) || blocked || pair.fieldChoice != null) {
            cancelDirect()
            return true
        }
        if (pair.separate) {
            val action = event.actionMasked
            val handled = super.dispatchTouchEvent(event)
            when (action) {
                MotionEvent.ACTION_DOWN ->
                    if (handled && pair.separate) {
                        directDown = event.downTime
                        directX = event.x
                        directY = event.y
                    }
                MotionEvent.ACTION_UP,
                MotionEvent.ACTION_CANCEL -> directDown = null
            }
            return handled
        }
        cancelDirect()
        if (!leading) return true
        if (
            event.pointerCount != 1 ||
                event.flags and MotionEvent.FLAG_WINDOW_IS_OBSCURED != 0 ||
                (Build.VERSION.SDK_INT >= 29 &&
                    event.flags and MotionEvent.FLAG_WINDOW_IS_PARTIALLY_OBSCURED != 0) ||
                event.buttonState and
                    (MotionEvent.BUTTON_SECONDARY or MotionEvent.BUTTON_TERTIARY) != 0
        ) {
            pair.abandon(pane)
            return true
        }
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                if (touching) {
                    pair.abandon(pane)
                    return true
                }
                if (!pair.usable(pane)) return true
                if (event.x !in 0f..<width.toFloat() || event.y !in 0f..<height.toFloat()) {
                    pair.abandon(pane)
                    return true
                }
                touching = true
                parent?.requestDisallowInterceptTouchEvent(true)
                if (
                    event.isFromSource(InputDevice.SOURCE_MOUSE) ||
                        event.isFromSource(InputDevice.SOURCE_STYLUS)
                ) {
                    event.submit(Act.PRESS)
                } else {
                    pending = PointF(event.x, event.y)
                    postDelayed(hold, ViewConfiguration.getLongPressTimeout().toLong())
                }
            }
            MotionEvent.ACTION_MOVE -> if (touching) event.advance(false)
            MotionEvent.ACTION_UP -> {
                if (touching) event.advance(true)
                touching = false
                parent?.requestDisallowInterceptTouchEvent(false)
            }
            MotionEvent.ACTION_CANCEL ->
                if (touching) {
                    if (pending != null) cancel() else pair.abandon(pane)
                }
            else -> pair.abandon(pane)
        }
        return true
    }

    override fun dispatchGenericMotionEvent(event: MotionEvent): Boolean {
        if (blocked || pair.fieldChoice != null) return true
        if (pair.separate) return super.dispatchGenericMotionEvent(event)
        if (!leading || touching) return true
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
        // Close the comparison, not something in the page.
        if (event.isCtrlPressed && event.keyCode == KeyEvent.KEYCODE_W) return false
        if (blocked) return true
        if (pair.historyShortcut(event) || pair.reloadShortcut(event) || pair.modeShortcut(event)) return true
        if (pair.separate) return super.dispatchKeyEvent(event)
        // AndroidView can receive hardware keys before the Activity shortcut handler.
        if (pair.leaderShortcut(event) || KeyEvent.isModifierKey(event.keyCode)) return true
        if (pair.fieldChoice != null || !leading) return true
        // The on-screen keyboard writes into the leading page by itself. Half
        // of its text must not reach the other pane as loose keys.
        if (event.flags and KeyEvent.FLAG_SOFT_KEYBOARD != 0) {
            pair.typedOnScreen()
            return child.dispatchKeyEvent(event)
        }
        val moves =
            if (
                event.keyCode == KeyEvent.KEYCODE_TAB && event.hasModifiers(KeyEvent.META_SHIFT_ON)
            )
                Act.BACK_TAB
            else if (event.hasNoModifiers())
                keys.entries.firstOrNull { it.value == event.keyCode }?.key
            else null
        if (moves == null) pair.key(pane, event)
        else if (event.action == KeyEvent.ACTION_DOWN) pair.gesture(pane, moves)
        return true
    }

    override fun type(event: KeyEvent): Boolean {
        if (blocked || child.parent !== this) return false
        child.dispatchKeyEvent(event)
        return true
    }

    private fun cancelDirect() {
        val down = directDown ?: return
        directDown = null
        val now = SystemClock.uptimeMillis()
        val event = MotionEvent.obtain(down, now, MotionEvent.ACTION_CANCEL, directX, directY, 0)
        event.source = InputDevice.SOURCE_TOUCHSCREEN
        try {
            super.dispatchTouchEvent(event)
        } finally {
            event.recycle()
        }
    }

    override fun cancel() {
        cancelDirect()
        if (touching || picking != null) parent?.requestDisallowInterceptTouchEvent(false)
        picking = null
        touching = false
        takePending()
        sliding = false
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

    // A native swipe retains its touch target. Follow the displacement from
    // this pane's own checked start, even if the finger passes its edge.
    private fun slide(step: ComparisonStep): Boolean {
        val down = start ?: return false
        if (abs(step.x) > 1 || abs(step.y) > 1) return false
        val dx = (step.x * width).toFloat()
        val dy = (step.y * height).toFloat()
        val end = step.action == Act.PAN_END
        // Never turn a short movement on a smaller pane into an unchecked tap.
        // The next step can still be longer.
        if (!sliding && hypot(dx, dy) <= slop) return !end
        // A pane that answers late can get the whole swipe at once.
        if (!sliding && end) touch(MotionEvent.ACTION_MOVE, startX + dx, startY + dy, down)
        val action = if (end) MotionEvent.ACTION_UP else MotionEvent.ACTION_MOVE
        sliding = !end
        if (end) start = null
        return touch(action, startX + dx, startY + dy, down)
    }

    override fun deliver(step: ComparisonStep): Boolean {
        if (blocked || child.parent !== this || width <= 0 || height <= 0 || step.pane != pane)
            return false
        if (step.action == Act.CANCEL) {
            cancel()
            return true
        }
        if (!step.x.isFinite() || !step.y.isFinite()) return false
        if (step.action == Act.PAN_MOVE || step.action == Act.PAN_END) return slide(step)
        if (sliding) return false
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
                start = down
                if (!touch(MotionEvent.ACTION_DOWN, x, y, down)) {
                    if (start == down) start = null
                    return false
                }
                return true
            }
            Act.RELEASE -> {
                val down = start ?: return false
                start = null
                touch(MotionEvent.ACTION_UP, x, y, down)
            }
            Act.MOVE ->
                if (start != null) touch(MotionEvent.ACTION_MOVE, x, y)
                else mouse(MotionEvent.ACTION_HOVER_MOVE, x, y, step)
            Act.WHEEL -> mouse(MotionEvent.ACTION_SCROLL, x, y, step)
            Act.INSPECT,
            Act.TYPE -> return false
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
