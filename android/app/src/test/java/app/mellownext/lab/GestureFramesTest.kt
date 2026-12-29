package app.mellownext.lab

import android.graphics.*
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(BrowserTestRunner::class)
@Config(application = StorageTestApplication::class, sdk = [35])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class GestureFramesTest {
    private fun pane(width: Int, button: Int): Bitmap {
        val bitmap = Bitmap.createBitmap(width, 210, Bitmap.Config.ARGB_8888)
        bitmap.eraseColor(Color.rgb(225, 228, 224))
        Canvas(bitmap).drawRect(4f, 4f, width / 2f - 4f, 80f, Paint().apply { color = button })
        return bitmap
    }

    @Test
    fun onlyDistinctCapturesInTheExpectedOrderPass() = runBlocking {
        val chromium = pane(181, Color.rgb(35, 85, 77))
        val gecko = pane(182, Color.rgb(99, 70, 138))
        assertTrue(checkTestPixels(listOf(chromium, gecko)))
        assertFalse(checkTestPixels(emptyList()))
        assertFalse(checkTestPixels(listOf(gecko, chromium)))
        assertFalse(checkTestPixels(listOf(chromium, chromium)))
        assertFalse(checkTestPixels(listOf(chromium, pane(280, Color.rgb(99, 70, 138)))))
        gecko.setPixel(135, 21, Color.BLACK)
        assertFalse(checkTestPixels(listOf(chromium, gecko)))
        chromium.eraseColor(Color.WHITE)
        assertFalse(checkTestPixels(listOf(chromium, gecko)))
    }
}
