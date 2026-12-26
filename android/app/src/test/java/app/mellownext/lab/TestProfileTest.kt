package app.mellownext.lab

import java.io.ByteArrayInputStream
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class TestProfileTest {
    @Test
    fun readsShortChunksToTheEnd() {
        val bytes = ByteArray(16383) { (it % 32).toByte() }
        val provider =
            object : ByteArrayInputStream(bytes) {
                override fun read(dst: ByteArray, off: Int, len: Int): Int =
                    super.read(dst, off, minOf(3, len))
            }
        assertArrayEquals(bytes, readTestProfile(provider))
    }

    @Test
    fun boundsProviderReads() {
        for (size in listOf(0, 16384, 1048576)) {
            val source = ByteArrayInputStream(ByteArray(size))
            assertThrows(IllegalArgumentException::class.java) { readTestProfile(source) }
            check(source.available() == (size - 16384).coerceAtLeast(0))
        }
    }
}
