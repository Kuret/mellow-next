package app.mellownext.lab

import java.io.ByteArrayInputStream
import java.io.File
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class UploadCopiesTest {
    @get:Rule val folder = TemporaryFolder()

    private fun snapshot(name: String, data: String, size: Long? = null): OpenedFile {
        val content = data.toByteArray()
        return OpenedFile(name, size ?: content.size.toLong(), ByteArrayInputStream(content))
    }

    @Test
    fun duplicateNamesStayDistinctAndSizesCountBytes() {
        val root = folder.newFolder()
        val files = runBlocking {
            copyForReview(root, 3, 5) {
                snapshot("Lake 雪.txt", listOf("ü", "雪", "")[it])
            }
        }
        try {
            assertEquals(5L, files.size)
            assertEquals(listOf(2L, 3L, 0L), files.entries.map { it.bytes })
            assertEquals(listOf("ü", "雪", ""), files.entries.map { it.file.readText() })
            assertTrue(files.entries.all { it.file.name == "Lake 雪.txt" })
            assertEquals(3, files.entries.map { it.file.parent }.distinct().size)
            assertFalse(files.toString().contains("Lake"))
        } finally {
            root.listFiles()!!.forEach(UploadCache::remove)
        }
        assertTrue(root.listFiles()!!.isEmpty())
    }

    @Test
    fun invalidNamesTruncatedFilesAndLimitsLeaveNothingToShare() {
        val root = folder.newFolder()
        suspend fun failAt(count: Int, file: () -> OpenedFile) {
            val result = runCatching {
                copyForReview(root, count, 10) {
                    if (it == count - 1) file() else snapshot("cover", "abc")
                }
            }
            assertTrue(result.isFailure)
            assertTrue(root.listFiles()!!.isEmpty())
        }
        runBlocking {
            failAt(17) { error("must be rejected before the first read") }
            failAt(0) { error("no inputs") }
            failAt(2) { snapshot("../outside", "x") }
            failAt(2) { snapshot("new\u202edoc", "bad") }
            failAt(2) { snapshot("short", "123", 4) }
            failAt(2) { snapshot("long", "123", 2) }
            failAt(2) { snapshot("over.txt", "abcdefgh") }
            failAt(2) { snapshot("over.bin", "", Long.MAX_VALUE) }
            failAt(2) { snapshot("unknown", "abc", -1) }
        }
    }

    @Test
    fun cancellationReleasesEveryInputAndDeletesIncompleteSets() {
        val root = folder.newFolder()
        var closed = 0
        runBlocking {
            launch {
                copyForReview(root, 2, 4) { i ->
                    OpenedFile(
                            "one",
                            1,
                            object : ByteArrayInputStream(byteArrayOf(8)) {
                                override fun close() {
                                    super.close()
                                    closed++
                                }
                            },
                        )
                        .also { if (i == 1) cancel() }
                }
            }
                .join()
        }
        assertEquals(2, closed)
        assertTrue(root.listFiles()!!.isEmpty())
    }

    @Test
    fun crashCleanupDoesNotFollowLinksToOtherStores() {
        val store = folder.newFile()
        store.writeText("preserve")
        val dir = folder.newFolder()
        java.nio.file.Files.createSymbolicLink(
            File(dir, "stale").toPath(),
            requireNotNull(store.parentFile).toPath(),
        )
        UploadCache.remove(dir)
        assertFalse(dir.exists())
        assertEquals("preserve", store.readText())
    }
}
