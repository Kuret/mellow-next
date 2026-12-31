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
        closed: Boolean = false,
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
                assertEquals(if (closed) null else source, core.currentVisit(source.id))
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
        windows(closed = true) { tab ->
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

    private suspend fun BrowserState.splitWithNeighbor(tab: MobileTab): String {
        wide = true
        val neighbor = core.openUrl(side.spaceId, "https://trail.example").id
        observe()
        split(tab.id, neighbor)
        drain()
        assertEquals(listOf(tab.id, neighbor), panes)
        return neighbor
    }

    private fun BrowserState.chooseFile(tab: MobileTab, body: Body): OfferedFile {
        downloads.offer(tab, response(body))
        val file = requireNotNull(downloads.active)
        assertTrue(downloads.choose(file))
        assertEquals(SavePhase.Choosing, file.phase)
        return file
    }

    private suspend fun BrowserState.assertPickerRejected(file: OfferedFile, body: Body) {
        var opened = false
        downloads.save(file) { opened = true }
        assertFalse(opened)
        assertTrue(body.closed)
        assertEquals(payload.size, body.available())
        assertNull(downloads.active)
    }

    private suspend fun BrowserState.assertPickerWrites(
        file: OfferedFile,
        body: Body,
        duringWrite: () -> Unit = {},
    ) {
        val target = folder.newFile()
        downloads.save(file) {
            assertEquals(SavePhase.Writing, it.phase)
            duringWrite()
            assertSame(file, downloads.active)
            saveDocument(write(target), it)
        }
        assertArrayEquals(payload, target.readBytes())
        assertTrue(body.closed)
        assertNull(downloads.active)
    }

    @Test
    fun aPeerMovingTheUnselectedPaneToAnotherSpaceInvalidatesItsPicker() = windows { tab ->
        val home = side.spaceId
        val other = core.createSpace("Reading")
        val neighbor = splitWithNeighbor(tab)
        focus(neighbor)
        tab.lifecycle(true, false)
        assertEquals(neighbor, selected)
        val body = Body(payload)
        val file = chooseFile(tab, body)
        foreground = false
        core.relocate(tab.id, DropTarget.SPACE, other)
        // The picker returns before the next sidebar refresh.
        assertNotNull(side.item(tab.id))
        assertNotNull(core.workspace(other).item(tab.id))
        assertPickerRejected(file, body)
        assertEquals(home, side.spaceId)
        assertEquals(neighbor, selected)
        assertNull(side.item(tab.id))
    }

    @Test
    fun changingSpaceInvalidatesThePickerForAnOrdinaryTab() = windows { tab ->
        val other = core.createSpace("Reading")
        observe()
        val body = Body(payload)
        val file = chooseFile(tab, body)
        changeSpace(other)
        assertEquals(other, side.spaceId)
        assertNull(side.item(tab.id))
        assertPickerRejected(file, body)
    }

    @Test
    fun followingTheSourceIntoAnotherSpaceDoesNotCarryThePicker() = windows { tab ->
        val other = core.createSpace("Reading")
        observe()
        val body = Body(payload)
        val file = chooseFile(tab, body)
        core.relocate(tab.id, DropTarget.SPACE, other)
        assertPickerRejected(file, body)
        assertEquals(other, side.spaceId)
        assertSame(tab, current)
        assertEquals("The tab closed or changed before the file was saved.", message)
    }

    @Test
    fun closingLocallyWhileChoosingReportsTheCancelledDownload() =
        windows(closed = true) { tab ->
            val body = Body(payload)
            val file = chooseFile(tab, body)
            closeTab(tab.id)
            drain()
            assertPickerRejected(file, body)
            assertEquals("The tab closed or changed before the file was saved.", message)
        }

    @Test
    fun hidingTheSessionDropsThePickerAndAnyNotice() = windows { tab ->
        val body = Body(payload)
        val file = chooseFile(tab, body)
        message = "Previous notice"
        core.lock()
        observe()
        assertTrue(side.locked)
        assertPickerRejected(file, body)
        assertNull(message)
        core.unlock()
        observe()
        assertNull(message)
    }

    @Test
    fun focusingTheOtherPaneKeepsThePickerValid() = windows { tab ->
        val neighbor = splitWithNeighbor(tab)
        val body = Body(payload)
        val file = chooseFile(tab, body)
        focus(neighbor)
        tab.lifecycle(true, false)
        assertEquals(neighbor, selected)
        assertTrue(tab.id in panes)
        foreground = false
        assertPickerWrites(file, body)
    }

    @Test
    fun changingSpaceKeepsThePickerValidForASharedEssential() = windows { tab ->
        val other = core.createSpace("Reading")
        core.relocate(tab.id, DropTarget.ESSENTIALS, "")
        observe()
        val body = Body(payload)
        val file = chooseFile(tab, body)
        changeSpace(other)
        assertEquals(other, side.spaceId)
        assertTrue(side.essentials.any { it.id == tab.id })
        assertPickerWrites(file, body)
    }

    @Test
    fun leavingTheSpaceDoesNotInterruptAWriteInProgress() = windows { tab ->
        val other = core.createSpace("Reading")
        observe()
        val body = Body(payload)
        val file = chooseFile(tab, body)
        assertPickerWrites(file, body) {
            changeSpace(other)
            assertNull(side.item(tab.id))
        }
    }

    @Test
    fun aPeerMovingTheUnselectedPaneDoesNotInterruptAWriteInProgress() = windows { tab ->
        val other = core.createSpace("Reading")
        val neighbor = splitWithNeighbor(tab)
        focus(neighbor)
        tab.lifecycle(true, false)
        val body = Body(payload)
        val file = chooseFile(tab, body)
        assertPickerWrites(file, body) {
            core.relocate(tab.id, DropTarget.SPACE, other)
            observe()
            assertNull(side.item(tab.id))
        }
    }

    @Test
    fun aPeerCloseDuringReviewDoesNotReportAnInterruptedSave() =
        windows(closed = true) { tab ->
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
