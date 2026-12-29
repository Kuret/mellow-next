package app.mellownext.lab

import android.graphics.Bitmap
import android.graphics.Rect
import android.os.Handler
import android.os.Looper
import android.view.PixelCopy
import android.view.View
import android.view.Window
import android.view.WindowManager
import app.mellownext.core.FrameBand
import app.mellownext.core.comparePixels
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.coroutines.resume
import kotlin.math.abs
import kotlinx.coroutines.*

internal class FrameRequest(val leader: Int)

internal class PixelMarks(val bitmap: Bitmap, val changed: Int, val compared: Int)

// Android exposes straight ARGB ints. The shared comparison uses BGRA
// bytes. Pass short bands so temporary UniFFI buffers stay bounded.
private fun Bitmap.band(top: Int, rows: Int, scratch: IntArray): FrameBand {
    val height = minOf(rows, this.height - top)
    val pixels = width * height
    getPixels(scratch, 0, width, 0, top, width, height)
    val bytes = ByteArray(pixels * 4)
    ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN).asIntBuffer().put(scratch, 0, pixels)
    return FrameBand(width, height, bytes)
}

private fun sameSize(w: Int, h: Int, w2: Int, h2: Int) =
    w in 1..4096 &&
        w2 in 1..4096 &&
        h in 1..4096 &&
        h2 in 1..4096 &&
        abs(w - w2) <= 1 &&
        abs(h - h2) <= 1 &&
        maxOf(w, w2) * maxOf(h, h2) <= 4 * 1024 * 1024

internal suspend fun compareFrames(reference: Bitmap, other: Bitmap, exact: Boolean): PixelMarks? {
    if (!sameSize(reference.width, reference.height, other.width, other.height)) return null
    val width = maxOf(reference.width, other.width)
    val height = maxOf(reference.height, other.height)
    return withContext(Dispatchers.Default) {
        val marks = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        val scratch = IntArray(width * minOf(height, 128))
        var changed = 0
        var compared = 0
        var y = 0
        while (y < height) {
            ensureActive()
            // Never strand a single unmatched scanline in its own band.
            val remaining = height - y
            val rows = if (remaining == 129) 127 else minOf(remaining, 128)
            val counts =
                comparePixels(reference.band(y, rows, scratch), other.band(y, rows, scratch), exact)
                    ?: return@withContext null
            val pixels = width * rows
            if (counts.highlights.size != pixels * 4) return@withContext null
            ByteBuffer.wrap(counts.highlights)
                .order(ByteOrder.LITTLE_ENDIAN)
                .asIntBuffer()
                .get(scratch, 0, pixels)
            marks.setPixels(scratch, 0, width, 0, y, width, rows)
            changed += counts.changed
            compared += counts.compared
            y += rows
        }
        PixelMarks(marks, changed, compared)
    }
}

internal fun View.paneBounds(window: Window): Rect? {
    if (
        !isAttachedToWindow ||
            !isShown ||
            !hasWindowFocus() ||
            rootView !== window.peekDecorView() ||
            width <= 0 ||
            height <= 0 ||
            alpha != 1f ||
            !isLaidOut ||
            isLayoutRequested
    )
        return null
    val bounds = Rect()
    if (!getLocalVisibleRect(bounds) || bounds != Rect(0, 0, width, height)) return null
    val position = IntArray(2)
    getLocationInWindow(position)
    bounds.offset(position[0], position[1])
    val decor = rootView
    if (!Rect(0, 0, decor.width, decor.height).contains(bounds)) return null
    return bounds
}

private fun Window.permitsComparison() =
    attributes.flags and WindowManager.LayoutParams.FLAG_SECURE == 0 &&
        peekDecorView()?.hasWindowFocus() == true

// GeckoView uses a TextureView here. Both page surfaces are visible in
// the same window buffer. Request only each page's rectangle, never the
// sidebar, another window or a device screenshot.
private suspend fun copyPane(window: Window, rect: Rect): Bitmap? =
    suspendCancellableCoroutine { continuation ->
        val output = Bitmap.createBitmap(rect.width(), rect.height(), Bitmap.Config.ARGB_8888)
        try {
            PixelCopy.request(
                window,
                Rect(rect),
                output,
                { status ->
                    if (continuation.isActive) {
                        continuation.resume(output.takeIf { status == PixelCopy.SUCCESS })
                    }
                },
                Handler(Looper.getMainLooper()),
            )
        } catch (_: IllegalArgumentException) {
            continuation.resume(null)
        }
    }

internal suspend fun capturePanes(
    window: Window,
    regions: () -> List<Rect>?,
    copy: suspend (Window, Rect) -> Bitmap? = ::copyPane,
): List<Bitmap>? {
    if (!window.permitsComparison()) return null
    val bounds = regions()?.takeIf { it.size == 2 } ?: return null
    val a = bounds[0]
    val b = bounds[1]
    val decor = window.decorView
    val available = Rect(0, 0, decor.width, decor.height)
    if (
        !available.contains(a) ||
            !available.contains(b) ||
            Rect.intersects(a, b) ||
            !sameSize(a.width(), a.height(), b.width(), b.height())
    )
        return null
    val captured =
        withTimeoutOrNull(1800) {
            coroutineScope {
                bounds
                    .map { rect ->
                        async(start = CoroutineStart.UNDISPATCHED) {
                            if (!window.permitsComparison()) null
                            else
                                copy(window, rect)?.takeIf {
                                    it.width == rect.width() && it.height == rect.height()
                                }
                        }
                    }
                    .awaitAll()
                    .filterNotNull()
            }
        }
    if (captured?.size != 2 || !window.permitsComparison() || regions() != bounds) return null
    return captured
}
