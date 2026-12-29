package app.mellownext.lab

import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Rect
import android.view.WindowManager
import androidx.activity.ComponentActivity
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(BrowserTestRunner::class)
@Config(application = StorageTestApplication::class, sdk = [35])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ComparisonPixelsTest {
    private fun solid(width: Int, height: Int, color: Int = Color.WHITE) =
        Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888).apply { eraseColor(color) }

    @Test
    fun compareInBandsThroughTheRealRustLibrary() = runBlocking {
        val a = solid(340, 257, Color.rgb(20, 112, 208))
        val b = solid(340, 257, Color.rgb(20, 112, 209))
        for (x in 40 until 90) for (y in 100 until 160) b.setPixel(x, y, Color.RED)
        val marks = requireNotNull(compareFrames(a, b, false))
        assertEquals(3000, marks.changed)
        assertEquals(340 * 257, marks.compared)
        assertEquals(Color.rgb(255, 162, 66), marks.bitmap.getPixel(40, 128))
        assertEquals(Color.rgb(55, 55, 55), marks.bitmap.getPixel(180, 256))
        assertEquals(340 * 257, compareFrames(a, b, true)?.changed)
        assertEquals(0, compareFrames(b, b, true)?.changed)
        assertEquals(Color.RED, b.getPixel(40, 123))
    }

    @Test
    fun onePartialRowOrColumnSurvivesATileBoundary() = runBlocking {
        val a = solid(211, 256)
        val b = solid(210, 257)
        for ((reference, other) in listOf(a to b, b to a)) {
            val marks = requireNotNull(compareFrames(reference, other, false))
            assertEquals(256 + 210, marks.changed)
            assertEquals(211 * 257 - 1, marks.compared)
            assertEquals(Color.rgb(255, 162, 66), marks.bitmap.getPixel(209, 256))
            assertEquals(Color.rgb(18, 18, 18), marks.bitmap.getPixel(210, 256))
        }
        assertNull(compareFrames(a, solid(210, 258), true))
    }

    @Test
    fun blockProtectedOrHiddenWindowsAndRejectResizesBetweenReplies() {
        val host = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val window = host.get().window
            host.windowFocusChanged(true)
            val bounds = listOf(Rect(10, 10, 55, 90), Rect(60, 10, 105, 90))
            val copies = mutableListOf<Rect>()
            fun take(read: () -> List<Rect>? = { bounds }) = runBlocking {
                capturePanes(window, read) { _, rect ->
                    copies += rect
                    solid(rect.width(), rect.height())
                }
            }
            assertEquals(2, take()?.size)
            assertEquals(bounds, copies)
            copies.clear()
            assertNull(take { listOf(bounds.first(), bounds.first()) })
            assertNull(take { listOf(bounds.first(), Rect(62, 10, 105, 90)) })
            assertNull(take { null })
            assertNull(take { listOf(Rect(-1, 10, 44, 90), bounds.last()) })
            assertNull(runBlocking { capturePanes(window, { bounds }) { _, _ -> solid(17, 18) } })
            window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
            assertNull(take())
            window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
            host.windowFocusChanged(false)
            assertNull(take())
            assertTrue(copies.isEmpty())
            host.windowFocusChanged(true)
            assertNull(take { bounds.takeIf { copies.isEmpty() } })
            assertEquals(2, copies.size)
            copies.clear()
            assertNull(
                runBlocking {
                    capturePanes(window, { bounds }) { _, rect ->
                        copies += rect
                        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
                        solid(rect.width(), rect.height())
                    }
                }
            )
            assertEquals(listOf(bounds.first()), copies)
        } finally {
            host.pause().stop().destroy()
        }
    }
}
