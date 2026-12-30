package app.mellownext.lab

import android.os.ParcelFileDescriptor
import app.mellownext.core.*
import java.io.ByteArrayInputStream
import java.io.File
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.mozilla.geckoview.WebResponse
import org.robolectric.annotation.Config

@RunWith(BrowserTestRunner::class)
@Config(sdk = [35])
class MobileDownloadsTest {
    @get:Rule val folder = TemporaryFolder()
    private val payload = "A lake in the mountains".toByteArray()

    private class Body(bytes: ByteArray) : ByteArrayInputStream(bytes) {
        var closed = false

        override fun close() {
            closed = true
            super.close()
        }
    }

    private fun response(
        body: Body,
        length: String? = payload.size.toString(),
        name: String = "Trail notes.txt",
        url: String = "https://files.test/map?ticket=redacted",
        status: Int = 200,
    ): WebResponse {
        val builder =
            WebResponse.Builder(url)
                .statusCode(status)
                .body(body)
                .header("content-disposition", "attachment; filename=\"$name\"")
        length?.let { builder.header("Content-Length", it) }
        return builder.build()
    }

    private fun windows(
        closedByPeer: Boolean = false,
        test: suspend BrowserState.(MobileTab) -> Unit,
    ) = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val source = core.openUrl("", "https://water.example")
            val state = BrowserState(core, io = Dispatchers.Unconfined)
            try {
                state.select(source.id)
                state.drain()
                val tab = requireNotNull(state.current)
                tab.lifecycle(true, true)
                state.test(tab)
                state.drain()
                assertEquals(if (closedByPeer) null else source, core.currentVisit(source.id))
            } finally {
                state.close()
            }
        }
    }

    private fun write(file: File) =
        ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_WRITE)

    @Test
    fun aSiteCannotCoverFullScreenVideoWithAPrompt() = windows { page ->
        val video = TestComparisonEngine()
        page.driver = video
        page.committed(page.url, true)
        page.finished(true)
        var exits = 0
        fun enter() = page.presentFullscreen(video, null) { exits++ }
        fun prompt() = page.questions.offer(QuestionKind.Alert, page.url, "Play") {}
        fun selectFile(): FileRequest? {
            page.uploads.userGesture()
            return page.uploads.offer(false) {}
        }
        enter()
        assertNotNull(fullscreen)
        assertFalse(page.links.offer("https://water.example/link"))
        assertNull(prompt())
        assertNull(selectFile())
        val hidden = Body(payload)
        downloads.offer(page, response(hidden))
        assertTrue(hidden.closed)
        assertNull(downloads.active)
        assertEquals(0, exits)
        page.exitFullscreen()

        assertNotNull(prompt())
        enter()
        assertNull(fullscreen)
        page.questions.cancel()
        assertNotNull(selectFile())
        enter()
        assertNull(fullscreen)
        page.uploads.reset()
        assertNull(page.uploads.current)
        assertTrue(page.links.offer("https://water.example/link"))
        enter()
        assertNull(fullscreen)
        page.links.reset()
        val visible = Body(payload)
        downloads.offer(page, response(visible))
        assertNotNull(downloads.active)
        enter()
        assertNull(fullscreen)
        assertEquals(5, exits)
        downloads.cancel()
        assertTrue(visible.closed)
    }

    @Test
    fun confirmThenWriteTheOriginalByteStreamOnce() = windows { tab ->
        val body = Body(payload)
        val before = core.sidebar().sequence
        downloads.offer(tab, response(body))
        val active = requireNotNull(downloads.active)
        assertEquals(SavePhase.Review, active.phase)
        assertEquals("Trail notes.txt", active.details.name)
        assertEquals("https://files.test", active.details.origin)
        assertEquals(payload.size.toLong(), active.length)
        downloads.save(active) { error("No picker result yet") }
        assertEquals(payload.size, body.available())
        assertFalse(body.closed)
        assertTrue(downloads.choose(active))
        assertFalse(downloads.choose(active))
        val target = folder.newFile()
        downloads.save(active) { saveDocument(write(target), it) }
        assertArrayEquals(payload, target.readBytes())
        assertEquals(active.written, payload.size.toLong())
        assertTrue(body.closed)
        assertNull(downloads.active)
        downloads.save(active) { error("Replayed picker result") }
        assertEquals(before, core.sidebar().sequence)
    }

    @Test
    fun unsafeAndUnwantedResponsesCloseUnread() = windows { tab ->
        val bad =
            listOf<(Body) -> WebResponse>(
                { response(it, "536870913") },
                { response(it, "-1") },
                { response(it, status = 404) },
                { response(it, url = "data:text/html,test") },
                { response(it, url = "https://name:password@files.test/test") },
            )
        for (make in bad) {
            val body = Body(payload)
            downloads.offer(tab, make(body))
            assertNull(downloads.active)
            assertTrue(body.closed)
            assertEquals(payload.size, body.available())
        }
        tab.lifecycle(false, false)
        val hidden = Body(payload)
        downloads.offer(tab, response(hidden))
        assertTrue(hidden.closed)
        assertNull(downloads.active)
        tab.lifecycle(true, true)
        val body = Body(payload)
        downloads.offer(tab, response(body, name = "photo.lnk"))
        val file = requireNotNull(downloads.active)
        assertEquals("photo.bin", file.details.name)
        val other = Body(payload)
        downloads.offer(tab, response(other))
        assertTrue(other.closed)
        assertSame(file, downloads.active)
        downloads.cancel(file)
        assertTrue(body.closed)
        assertEquals(payload.size, body.available())
    }

    @Test
    fun aPeerCloseWhileChoosingAFileReportsTheCancelledDownload() =
        windows(closedByPeer = true) { tab ->
            val body = Body(payload)
            downloads.offer(tab, response(body))
            val file = requireNotNull(downloads.active)
            assertTrue(downloads.choose(file))
            foreground = false
            core.closeTab(tab.id)
            // The result can arrive on the UI thread before the first resumed frame.
            var wrote = false
            downloads.save(file) { wrote = true }
            assertFalse(wrote)
            assertTrue(body.closed)
            assertNull(downloads.active)
            assertEquals("The tab closed or changed before the file was saved.", message)
            observe()
            assertFalse(tab.alive)
        }

    @Test
    fun aPeerCloseDuringReviewDoesNotReportAnInterruptedSave() =
        windows(closedByPeer = true) { tab ->
            val body = Body(payload)
            downloads.offer(tab, response(body))
            core.closeTab(tab.id)
            observe()
            assertTrue(body.closed)
            assertNull(downloads.active)
            assertNull(message)
        }

    @Test
    fun cannotReuseAnOldPickerGrantForTheNextResponse() = windows { tab ->
        val first = Body(payload)
        downloads.offer(tab, response(first))
        val old = requireNotNull(downloads.active)
        assertTrue(downloads.choose(old))
        downloads.cancel(old)
        val body = Body(payload)
        downloads.offer(tab, response(body, null))
        val current = requireNotNull(downloads.active)
        assertTrue(downloads.choose(current))
        downloads.save(old) { error("Stale result") }
        assertSame(current, downloads.active)
        assertFalse(body.closed)
        tabs[tab.id]?.recover()
        assertTrue(body.closed)
        downloads.save(current) { error("The tab was detached") }
        assertNull(downloads.active)
    }

    @Test
    fun noOverwriteAndNoPartialBytesAfterAnInterruptedResponse() = windows { tab ->
        for (test in listOf("nonempty", "short", "overrun", "cancelled")) {
            val body = Body(payload)
            downloads.offer(tab, response(body, if (test == "short") "123" else null))
            val file = requireNotNull(downloads.active)
            assertTrue(downloads.choose(file))
            val target = folder.newFile()
            if (test == "nonempty") target.writeText("existing")
            if (test == "overrun") file.details.maxBytes = 7uL
            downloads.save(file) {
                if (test == "cancelled") {
                    downloads.cancel(it)
                    return@save
                }
                saveDocument(write(target), it)
            }
            assertTrue(body.closed)
            assertEquals(if (test == "nonempty") "existing" else "", target.readText())
            assertNull(downloads.active)
        }
    }

    @Test
    fun aHiddenSpaceDropsThePendingStream() = windows { tab ->
        val body = Body(payload)
        downloads.offer(tab, response(body))
        val current = requireNotNull(downloads.active)
        park()
        assertNull(downloads.active)
        assertTrue(body.closed)
        assertFalse(downloads.choose(current))
    }
}
