package app.mellownext.lab

import android.graphics.Bitmap
import android.graphics.Color
import app.mellownext.core.Session
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class SiteIconsTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun onlyACompleteGeckoRasterIsAccepted() {
        val input = ByteArray(24 * 24 * 4) { (it % 251).toByte() }
        val payload = java.util.Base64.getEncoder().encodeToString(input)
        assertArrayEquals(input, requireNotNull(readGeckoIcon("icon:" + payload)).bgra)
        assertNull(readGeckoIcon("icon:" + payload.drop(1)))
        assertNull(readGeckoIcon("icon:" + "!".repeat(payload.length)))
        assertNull(readGeckoIcon("data:" + payload))
        assertNull(readGeckoIcon("icon:" + payload + payload))
    }

    @Test
    fun rasterConversionUsesBgraAndRejectsOversizeOrTruncatedRecords() {
        val image = Bitmap.createBitmap(96, 48, Bitmap.Config.ARGB_8888)
        image.eraseColor(Color.rgb(0x10, 0x20, 0x30))
        val data = requireNotNull(SitePixels.from(image))
        assertEquals(48, data.width)
        assertEquals(24, data.height)
        assertArrayEquals(byteArrayOf(0x30, 0x20, 0x10, -1), data.bgra.sliceArray(0..3))
        assertEquals(image.getPixel(0, 0), requireNotNull(data.bitmap()).getPixel(0, 0))
        assertNull(SitePixels(64, 64, ByteArray(7)).bitmap())
        assertNull(SitePixels(0, 0, ByteArray(0)).bitmap())
        assertNull(SitePixels(Int.MAX_VALUE, 32, ByteArray(0)).bitmap())
        assertNull(SitePixels.from(Bitmap.createBitmap(513, 1, Bitmap.Config.ARGB_8888)))
        image.recycle()
        assertNull(SitePixels.from(image))
    }

    @Test
    fun aLocalIconSurvivesRestartWithoutOpeningThePage() = runBlocking {
        val path = folder.newFolder().path
        val image = SitePixels(1, 1, byteArrayOf(0x40, 0x30, 0x20, -1))
        Session.open(path, null).use { core ->
            val state = BrowserState(core)
            state.open("lake.test")
            state.drain()
            val tab = requireNotNull(state.current)
            tab.receivedIcon(tab.url, image)
            tab.committed(tab.url, false)
            tab.receivedIcon(tab.url, image)
            tab.committed(tab.url, true)
            tab.receivedIcon("https://other.test/", image)
            state.drain()
            assertNull(tab.icon)
            assertTrue(core.savedIcons().isEmpty())
            tab.receivedIcon(tab.url, image)
            state.drain()
            assertArrayEquals(image.bgra, core.savedIcons().single().bgra)
            state.close()
        }
        Session.open(path, null).use { core ->
            val state = BrowserState(core)
            state.drain()
            val row = state.side.rows.single()
            assertTrue(state.tabs.isEmpty())
            assertEquals(
                Color.rgb(0x20, 0x30, 0x40),
                requireNotNull(state.savedIcon(row)).getPixel(0, 0),
            )
            assertNull(state.savedIcon(row.copy(navigationId = "other")))
            core.lock()
            state.observe()
            assertNull(state.savedIcon(row))
            core.unlock()
            state.observe()
            state.drain()
            assertNotNull(state.savedIcon(row))
            state.clearHistory()
            state.drain()
            assertNull(state.savedIcon(row))
            assertTrue(core.savedIcons().isEmpty())
            state.close()
        }
    }
}
