package app.mellownext.lab

import android.graphics.BitmapFactory
import androidx.camera.core.ImageProxy
import com.google.zxing.BarcodeFormat
import com.google.zxing.qrcode.QRCodeWriter
import java.lang.reflect.Proxy
import java.nio.ByteBuffer
import org.junit.Assert.*
import org.junit.Test

internal fun verifyScannable(encoded: ByteArray, expected: String) {
    val bitmap = requireNotNull(BitmapFactory.decodeByteArray(encoded, 0, encoded.size))
    val size = bitmap.width
    assertEquals(size, bitmap.height)
    val pixels = IntArray(size * size)
    bitmap.getPixels(pixels, 0, size, 0, 0, size, size)
    bitmap.recycle()
    val stride = size + 27
    val start = 6
    val bytes = ByteBuffer.allocateDirect(start + stride * (size - 1) + size)
    repeat(size) { y ->
        repeat(size) { x ->
            bytes.put(start + y * stride + x, pixels[(size - x - 1) * size + y].toByte())
        }
    }
    bytes.position(start)
    assertTrue(expected == readLinkQr(bytes.asReadOnlyBuffer(), size, size, stride))
    assertEquals(start, bytes.position())
    assertNull(readLinkQr(bytes, size, size, stride + 1))
}

class LinkScannerTest {
    @Test
    fun unrelatedCodesStayOutOfReview() {
        val n = 512
        for (text in
            listOf(
                "https://test.example/",
                "mellow-link-v1:with space",
                "mellow-link-v1:" + "x".repeat(768),
            )) {
            val image = QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, n, n)
            val luminance = ByteArray(n * n) { if (image[it % n, it / n]) 0 else -1 }
            assertNull(readLinkQr(ByteBuffer.wrap(luminance), n, n, n))
        }
    }

    @Test
    fun theServerScannerAcceptsOnlyServerChanges() {
        val n = 480
        fun scan(text: String, server: Boolean): String? {
            val image = QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, n, n)
            val luminance = ByteArray(n * n) { if (image[it % n, it / n]) 0 else -1 }
            return readLinkQr(ByteBuffer.wrap(luminance), n, n, n, server)
        }
        val text = "mellow-server-v1:" + "B".repeat(265)
        assertEquals(text, scan(text, true))
        assertNull(scan(text, false))
        assertNull(scan("mellow-setup-v1:invitation", true))
        assertNull(scan("mellow-server-v1:line break", true))
    }

    @Test
    fun unreadableFramesAreClosed() {
        var closed = 0
        val frame =
            Proxy.newProxyInstance(
                ImageProxy::class.java.classLoader,
                arrayOf(ImageProxy::class.java),
            ) { _, method, _ ->
                when (method.name) {
                    "getPlanes" -> emptyArray<ImageProxy.PlaneProxy>()
                    "close" -> {
                        closed++
                        null
                    }
                    else -> error("Unexpected call")
                }
            } as ImageProxy
        assertNull(scanFrame(frame))
        assertEquals(1, closed)
    }
}
