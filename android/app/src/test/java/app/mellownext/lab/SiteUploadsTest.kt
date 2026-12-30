package app.mellownext.lab

import app.mellownext.core.*
import java.io.File
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class SiteUploadsTest {
    @get:Rule val folder = TemporaryFolder()

    private fun runPage(protected: Boolean = false, test: suspend (MobileTab) -> Unit) {
        Session.open(folder.newFolder().path, null).use { core ->
            core.openUrl("", "https://water.example:8443/path")
            val page =
                MobileTab(
                    core.sidebar().rows.single(),
                    Engine.Gecko,
                    { tab, action -> tab.document.action(core) },
                    { _, _ -> error("Unexpected popup") },
                    if (protected) null else MobileSites(core.mobileSiteId()),
                )
            try {
                page.lifecycle(true, true)
                page.committed(page.url, true)
                runBlocking { test(page) }
            } finally {
                page.destroy()
            }
        }
    }

    private fun SiteUploads.ask(multiple: Boolean = false, respond: (List<File>?) -> Unit) = run {
        userGesture()
        requireNotNull(offer(multiple, respond))
    }

    private suspend fun SiteUploads.readSample(request: FileRequest, count: Int = 1): Boolean =
        read(request, count, { folder.newFolder() }) { i ->
            OpenedFile("Morning $i.txt", 5, "proof".byteInputStream())
        }

    @Test
    fun onlyASeparateReviewCanReturnFilesToTheFocusedTab() = runPage { page ->
        val files = page.uploads
        assertNull(files.offer(false) { fail() })
        val sent = mutableListOf<File>()
        val first = files.ask(true) { sent += requireNotNull(it) }
        assertEquals("https://water.example:8443", first.origin)
        assertFalse(files.share(first))
        assertTrue(files.choose(first))
        assertFalse(files.choose(first))
        page.lifecycle(false, false)
        assertTrue(files.readSample(first, 2))
        assertEquals(UploadStage.Review, first.stage)
        assertTrue(sent.isEmpty())
        assertFalse(files.share(first))
        page.lifecycle(true, true)
        assertFalse(page.edited)
        assertTrue(files.share(first))
        assertTrue(page.edited)
        assertFalse(files.share(first))
        assertEquals(listOf("proof", "proof"), sent.map { it.readText() })
        assertNull(files.current)
        assertNull(files.offer(true) { fail() })
        page.destroy()
        withTimeout(3000) { while (sent.any(File::exists)) delay(10) }
    }

    @Test
    fun stalePickerCannotShareWithANewAddressOrADifferentTab() = runPage { page ->
        val files = page.uploads
        var denied = 0
        fun request() = files.ask {
            assertNull(it)
            denied++
        }
        val navigating = request()
        assertTrue(files.choose(navigating))
        page.started()
        page.committed("https://water.example:8443/other", true)
        val current = request()
        assertTrue(files.choose(current))
        files.cancel(navigating)
        assertFalse(files.readSample(navigating))
        assertTrue(files.readSample(current))
        page.lifecycle(true, false)
        assertFalse(files.share(current))
        page.lifecycle(true, true)
        val multi = request()
        assertTrue(files.choose(multi))
        assertFalse(files.readSample(multi, 2))
        val closed = request()
        assertTrue(files.choose(closed))
        page.recover()
        assertFalse(files.readSample(closed))
        files.userGesture()
        assertNull(files.offer(true) { fail() })
        assertEquals(4, denied)
        assertFalse(page.edited)
    }

    @Test
    fun latePickerFilesAfterTheTabClosesNeverReachThePage() = runPage { page ->
        val files = page.uploads
        val sent = mutableListOf<List<File>?>()
        val request = files.ask { sent += it }
        assertTrue(files.choose(request))
        assertEquals(UploadStage.Picking, request.stage)
        page.destroy()
        assertEquals(listOf(null), sent)
        assertNull(files.current)
        assertFalse(files.readSample(request))
        assertFalse(files.share(request))
        files.cancel(request)
        assertEquals(1, sent.size)
        assertFalse(page.edited)
    }

    @Test
    fun protectedPagesNeverReceiveAnUploadDialog() =
        runPage(true) { page ->
            page.uploads.userGesture()
            assertNull(page.uploads.offer(false) { fail() })
        }

    @Test
    fun requestsCannotOverlapOrShareFocusWithASiteQuestion() = runPage { page ->
        var replies = 0
        val files = page.uploads
        val r = files.ask {
            assertNull(it)
            replies++
        }
        files.userGesture()
        assertNull(files.offer(false) { fail() })
        assertNull(page.questions.offer(QuestionKind.Alert, page.url, "Look") { fail() })
        files.cancel()
        files.cancel(r)
        assertEquals(1, replies)
        assertNotNull(page.questions.offer(QuestionKind.Alert, page.url, "Look") {})
        files.userGesture()
        assertNull(files.offer(false) { fail() })
    }
}
