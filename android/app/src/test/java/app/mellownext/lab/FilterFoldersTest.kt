package app.mellownext.lab

import java.io.File
import java.io.FileNotFoundException
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class FilterFoldersTest {
    @get:Rule val folder = TemporaryFolder()

    private fun assets(change: (MutableMap<String, ByteArray>) -> Unit = {}): Map<String, ByteArray> {
        val library = "library".toByteArray()
        val files =
            mutableMapOf(
                "lists/easylist.txt.gz" to byteArrayOf(31, -117, 8),
                "ublock/library.json" to library,
                "ublock/pin.json" to """{"library_sha256":"${sha256(library)}"}""".toByteArray(),
            )
        val index = files.entries.joinToString("") { "${sha256(it.value)}  ${it.key}\n" }
        change(files)
        return files.mapKeys { assetName(it.key) } + (SHIPPED_INDEX to index.toByteArray())
    }

    private fun Map<String, ByteArray>.unpack(into: File) =
        unpackFilters(into) { (this[it] ?: throw FileNotFoundException(it)).inputStream() }

    @Test
    fun theShippedFilesAreUnpackedOncePerVersion() {
        val root = folder.newFolder()
        val files = assets()
        assertTrue("lists/easylist.txt.gz.dat" in files)
        val first = files.unpack(root)
        assertEquals(root, first.data)
        assertArrayEquals(
            files["lists/easylist.txt.gz.dat"],
            File(first.shipped, "lists/easylist.txt.gz").readBytes(),
        )
        val stamp = File(first.shipped, "ublock/library.json").apply { setLastModified(1000) }
        assertEquals(first.shipped, files.unpack(root).shipped)
        assertEquals(1000, stamp.lastModified())
    }

    @Test
    fun aDamagedOrForeignFileIsNeverUsed() {
        val root = folder.newFolder()
        val broken =
            listOf(
                assets { it["lists/easylist.txt.gz"] = byteArrayOf(0) },
                assets { it["ublock/library.json"] = "other".toByteArray() },
                assets { it["ublock/pin.json"] = """{"library_sha256":"00"}""".toByteArray() },
                assets { it.remove("lists/easylist.txt.gz") },
            )
        for (files in broken) assertTrue(runCatching { files.unpack(root) }.isFailure)
        assertTrue(File(root, "blocking-shipped").listFiles().orEmpty().isEmpty())
        // A later try with good files still works.
        assertTrue(assets().unpack(root).shipped.isDirectory)
    }
}
