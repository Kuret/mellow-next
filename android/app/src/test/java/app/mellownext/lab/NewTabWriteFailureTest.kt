package app.mellownext.lab

import android.database.sqlite.SQLiteDatabase
import app.mellownext.core.LabException
import app.mellownext.core.Session
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.annotation.SQLiteMode

@RunWith(BrowserTestRunner::class)
@SQLiteMode(SQLiteMode.Mode.NATIVE)
class NewTabWriteFailureTest {
    @get:Rule val folder = TemporaryFolder()

    // Robolectric and the session link separate copies of SQLite. Keep one
    // helper connection until teardown so it never unlinks a live WAL between
    // creating and removing the trigger.
    private val journals = mutableMapOf<java.io.File, SQLiteDatabase>()

    @org.junit.After
    fun closeJournals() {
        journals.values.forEach { it.close() }
    }

    private fun journal(dir: java.io.File, sql: String) {
        val db =
            journals.getOrPut(dir) {
                val database = requireNotNull(dir.listFiles()).single { it.extension == "sqlite" }
                SQLiteDatabase.openDatabase(
                    database.path,
                    null,
                    SQLiteDatabase.OPEN_READWRITE or SQLiteDatabase.ENABLE_WRITE_AHEAD_LOGGING,
                )
            }
        db.execSQL(sql)
    }

    private fun failWrites(dir: java.io.File) =
        journal(
            dir,
            "CREATE TRIGGER reject_test_write BEFORE INSERT ON journal BEGIN SELECT RAISE(ABORT, 'test write failure'); END",
        )

    private fun allowWrites(dir: java.io.File) = journal(dir, "DROP TRIGGER reject_test_write")

    @Test
    fun failedLocalWritesReturnInputWithoutReopeningOverNewGestures() {
        val dir = folder.newFolder()
        Session.open(dir.path, null).use { core ->
            val state = BrowserState(core)
            try {
                val space = state.side.spaceId
                val before = core.workspace(space).rows
                val revision = core.revision()
                failWrites(dir)
                // Prove the fault reaches the real write, not validation or a missing Space.
                try {
                    core.openUrl(space, "https://probe.test/")
                    fail("Expected a local save failure")
                } catch (_: LabException.Save) {
                    // Expected.
                }
                runBlocking {
                    state.show(Card.New)
                    val request = requireNotNull(state.sheet)
                    state.openNew("fresh.test", request)
                    state.drain()
                    assertEquals(request.copy(hint = "fresh.test"), state.sheet)
                    assertEquals("Could not save this edit.", state.message)
                    assertEquals(before, core.workspace(space).rows)
                    assertEquals(revision, core.revision())

                    state.openNew("fresh.test", requireNotNull(state.sheet))
                    state.show(Card.History)
                    state.dismiss()
                    state.show(Card.New, hint = "later text")
                    val later = state.sheet
                    state.drain()
                    assertEquals(later, state.sheet)
                    assertEquals("later text", state.sheet?.hint)
                    assertEquals(before, core.workspace(space).rows)
                    assertEquals(revision, core.revision())
                }
            } finally {
                state.close()
            }
        }
    }

    @Test
    fun failedExistingAddressWriteRestoresInputForItsTab() {
        val dir = folder.newFolder()
        Session.open(dir.path, null).use { core ->
            val space = core.sidebar().spaceId
            val target = core.openUrl(space, "https://original.test/")
            val sibling = core.openUrl(space, "https://sibling.test/")
            val state = BrowserState(core)
            try {
                runBlocking {
                    state.select(sibling.id)
                    state.drain()
                    assertNull(state.tabs[target.id])
                    val before = core.workspace(space).rows
                    val revision = core.revision()
                    failWrites(dir)
                    try {
                        core.navigate(target.id, target.navigationId, "https://probe.test/")
                        fail("Expected a local save failure")
                    } catch (_: LabException.Save) {
                        // Expected.
                    }
                    state.show(Card.Address, target.id)
                    val request = requireNotNull(state.sheet)
                    state.open("edited.test", target.id)
                    state.drain()
                    assertEquals(request.copy(hint = "edited.test"), state.sheet)
                    assertEquals("Could not save this edit.", state.message)
                    assertEquals(sibling.id, state.selected)
                    assertEquals(before, core.workspace(space).rows)
                    assertEquals(revision, core.revision())

                    state.open("edited.test", target.id)
                    state.show(Card.History)
                    state.dismiss()
                    state.show(Card.New, hint = "later text")
                    val later = state.sheet
                    state.drain()
                    assertEquals(later, state.sheet)
                    assertEquals(sibling.id, state.selected)
                    assertEquals(before, core.workspace(space).rows)
                    assertEquals(revision, core.revision())
                }
            } finally {
                state.close()
            }
        }
    }

    @Test
    fun failedLiveCommitKeepsTheDisplayedPageOutOfTheSidebarAndRecoverable() {
        val dir = folder.newFolder()
        Session.open(dir.path, null).use { core ->
            val space = core.sidebar().spaceId
            val start = core.openUrl(space, "https://a.test/")
            val state = BrowserState(core)
            try {
                runBlocking {
                    state.select(start.id)
                    val page = requireNotNull(state.current)
                    page.started()
                    page.committed(start.url, true)
                    page.finished(true)
                    state.drain()
                    val saved = requireNotNull(core.currentVisit(start.id))
                    val before = core.workspace(space).rows
                    assertEquals(listOf(start.url), core.recent().map { it.url })
                    core.clearHistory()
                    val revision = core.revision()
                    failWrites(dir)
                    try {
                        core.navigate(saved.id, saved.navigationId, "https://probe.test/")
                        fail("Expected a local save failure")
                    } catch (_: LabException.Save) {
                        // Expected.
                    }
                    // The renderer already shows the next document. Only its save fails.
                    val shown = "https://b.test/"
                    page.started()
                    page.committed(shown, true)
                    state.trim(0, parked = true)
                    assertSame(page, state.current)
                    state.drain()
                    assertTrue(page.addressUnsaved && state.hasLocalEdits)
                    assertEquals(
                        "Couldn’t save the new address. Copy it before closing this page.",
                        state.message,
                    )
                    allowWrites(dir)

                    // Late callbacks run with working storage, while A is still saved.
                    page.named(shown, "Second")
                    page.receivedIcon(shown, SitePixels(1, 1, byteArrayOf(0x40, 0x30, 0x20, -1)))
                    page.finished(true)
                    state.drain()
                    assertEquals(start.url, before.single().url)
                    assertEquals(before, core.workspace(space).rows)
                    assertEquals(saved, core.currentVisit(start.id))
                    assertTrue(core.recent().isEmpty())
                    assertTrue(core.savedIcons().isEmpty())
                    assertEquals("Second", page.title)
                    assertNotNull(page.icon)
                    assertEquals(revision, core.revision())
                    assertSame(page, state.current)
                    assertEquals(shown, page.url)
                    assertTrue(page.alive && !page.recovered && !page.edited)

                    // Nothing was typed, but the sidebar cannot reload this address.
                    state.trim(0, parked = true)
                    assertSame(page, state.tabs[start.id])
                    assertTrue(page.alive)

                    core.closeTab(start.id)
                    state.observe()
                    val copy = state.recovered.single()
                    assertSame(page, state.tabs[copy])
                    assertSame(page, state.current)
                    assertEquals(shown, page.url)
                    assertTrue(page.alive && page.recovered && !page.edited)
                    assertTrue(core.workspace(space).rows.isEmpty())
                    state.trim(0, parked = true)
                    assertSame(page, state.tabs[copy])
                    assertTrue(page.alive)

                    state.reopenAddress(copy)
                    state.drain()
                    assertEquals(shown, core.workspace(space).rows.single().url)
                }
            } finally {
                state.close()
            }
        }
    }

    @Test
    fun onlyTheLastQueuedAddressCanWarnOrPreventEviction() {
        val dir = folder.newFolder()
        Session.open(dir.path, null).use { core ->
            val start = core.openUrl(core.sidebar().spaceId, "https://a.test/")
            val state = BrowserState(core)
            try {
                runBlocking {
                    state.select(start.id)
                    val page = requireNotNull(state.current)
                    page.committed(start.url, true)
                    page.finished(true)
                    state.drain()

                    failWrites(dir)
                    val next = "https://a.test/next"
                    page.committed(next, true, sameDocument = true)
                    // Returning to the saved URL needs no journal write.
                    page.committed(start.url, true, sameDocument = true)
                    state.trim(0, parked = true)
                    assertSame(page, state.tabs[start.id])
                    state.drain()
                    assertNull(state.message)
                    assertFalse(page.addressUnsaved)

                    page.committed(next, true, sameDocument = true)
                    state.drain()
                    assertTrue(page.addressUnsaved && state.hasLocalEdits)
                    assertNotNull(state.message)
                    assertEquals(start.url, core.currentVisit(start.id)?.url)

                    allowWrites(dir)
                    page.started()
                    page.committed(next, true)
                    page.finished(true)
                    state.drain()
                    assertEquals(next, core.currentVisit(start.id)?.url)
                    assertFalse(page.addressUnsaved)
                    assertNull(state.message)
                    assertFalse(state.hasLocalEdits)
                    state.trim(0, parked = true)
                    assertFalse(page.alive)
                    assertNull(state.tabs[start.id])
                }
            } finally {
                state.close()
            }
        }
    }
}
