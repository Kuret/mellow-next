package app.mellownext.lab

import android.content.Context
import android.view.*

/** Asks for focus on every touch when it [grabs], as GeckoView and WebView do. */
internal class TestComparisonEngine(
    private val mark: Boolean = false,
    private val grabs: Boolean = false,
) : NativePage {
    val touches = mutableListOf<Pair<Int, Float>>()
    val generic = mutableListOf<Int>()
    val keys = mutableListOf<Int>()
    val travels = mutableListOf<Boolean>()
    val loads = mutableListOf<String>()
    var reloads = 0
    var released = false
    var closed = false
    var viewport = 0 to 0
        private set

    override fun attach(context: Context): View =
        object : View(context) {
            init {
                isFocusableInTouchMode = grabs
            }

            override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
                viewport = w to h
            }

            override fun onDraw(canvas: android.graphics.Canvas) {
                val paint = android.graphics.Paint()
                canvas.drawRGB(20, 112, if (mark) 209 else 208)
                if (mark) {
                    paint.color = android.graphics.Color.RED
                    canvas.drawRect(40f, 100f, 90f, 160f, paint)
                }
            }

            override fun dispatchTouchEvent(event: MotionEvent): Boolean {
                touches += event.actionMasked to event.x
                if (grabs && event.actionMasked == MotionEvent.ACTION_DOWN) requestFocus()
                return true
            }

            override fun dispatchGenericMotionEvent(event: MotionEvent): Boolean {
                generic += event.actionMasked
                return true
            }

            override fun dispatchKeyEvent(event: KeyEvent): Boolean {
                keys += event.keyCode
                return true
            }
        }

    override fun release(view: View) {
        released = true
    }

    override fun present(visible: Boolean, focused: Boolean) = Unit

    override fun go(url: String) {
        loads += url
    }

    override fun stop() = Unit

    override fun reload() {
        reloads++
    }

    override fun back() {
        travels += false
    }

    override fun forward() {
        travels += true
    }

    override fun find(text: String, backward: Boolean) = Unit

    override fun close() {
        closed = true
    }
}
