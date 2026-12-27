package app.mellownext.lab

import java.io.ByteArrayOutputStream
import java.io.File
import org.junit.Assert.*
import org.junit.Test

class SignedBlockerTest {
    @Test
    fun requiresTheCompletePinnedPackage() {
        val payload = "abc".toByteArray()
        val known = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        val output = ByteArrayOutputStream()
        checkedCopy(payload.inputStream(), output, known)
        assertArrayEquals(payload, output.toByteArray())
        for (input in listOf("", "ab", "abc!", "abc")) {
            val rejected = ByteArrayOutputStream()
            assertThrows(IllegalArgumentException::class.java) {
                checkedCopy(input.byteInputStream(), rejected, known, if (input == "abc") 2 else 4)
            }
        }
        assertTrue(SIGNED_PACKAGE.endsWith("ublock_origin-$UBO_VERSION.xpi"))
    }

    @Test
    fun verifyDownloadedFirefoxPackageWhenAvailable() {
        val cached = System.getenv("MELLOW_UBO_CHECK") ?: return
        val output = ByteArrayOutputStream()
        File(cached).inputStream().use { checkedCopy(it, output, UBO_DIGEST) }
        assertTrue(output.size() > 1000000)
    }
}
