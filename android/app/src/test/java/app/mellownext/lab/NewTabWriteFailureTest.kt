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

    private fun failWrites(dir: java.io.File) {
        val database = requireNotNull(dir.listFiles()).single { it.extension == "sqlite" }
        SQLiteDatabase.openDatabase(database.path, null, SQLiteDatabase.OPEN_READWRITE).use { db ->
            db.execSQL(
                "CREATE TRIGGER reject_test_write BEFORE INSERT ON journal BEGIN SELECT RAISE(ABORT, 'test write failure'); END"
            )
        }
    }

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
}
