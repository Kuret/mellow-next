package app.mellownext.lab

import android.graphics.Bitmap
import android.graphics.Color
import android.view.Window
import kotlin.math.abs
import kotlinx.coroutines.delay

private fun Int.closeTo(expected: Int) =
    Color.alpha(this) == 255 &&
        abs(Color.red(this) - Color.red(expected)) <= 6 &&
        abs(Color.green(this) - Color.green(expected)) <= 6 &&
        abs(Color.blue(this) - Color.blue(expected)) <= 6

// Sample the flat areas above the text in the two controls in linked.html.
// The button varies by engine. The field has the same color in both.
internal suspend fun checkTestPixels(frames: List<Bitmap>): Boolean {
    if (frames.size != 2) return false
    val buttons = intArrayOf(0xff23554d.toInt(), 0xff63468a.toInt())
    for ((i, frame) in frames.withIndex()) {
        val x = frame.width / 4
        val y = frame.height / 10
        if (
            !frame.getPixel(x, y).closeTo(buttons[i]) ||
                !frame.getPixel(3 * x, y).closeTo(0xffe1e4e0.toInt())
        )
            return false
    }
    val marks = compareFrames(frames[0], frames[1], false) ?: return false
    val x = marks.bitmap.width / 4
    val y = marks.bitmap.height / 10
    val orange = Color.rgb(255, 162, 66)
    return marks.changed in 1 until marks.compared &&
        marks.bitmap.getPixel(x, y) == orange &&
        marks.bitmap.getPixel(3 * x, y) != orange
}

internal suspend fun checkGestureFrames(pair: MobileComparison, window: Window): Boolean {
    pair.inspect()
    val request = pair.inspection ?: return false
    try {
        // The checks app can scroll the test panes into view on a small display.
        delay(220)
        val frames = capturePanes(window, { pair.regions(window, request) }) ?: return false
        return checkTestPixels(frames) && pair.inspection === request
    } finally {
        if (pair.inspection === request) pair.stopInspection()
    }
}
