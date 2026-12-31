package app.mellownext.lab

import android.os.Looper
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import app.mellownext.core.Action
import app.mellownext.core.LabException
import app.mellownext.core.Session
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * Hold one edit on the I/O thread so the edits after it are still queued when the Activity goes.
 */
@RunWith(BrowserTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = StorageTestApplication::class, sdk = [35], qualifiers = "w412dp-h880dp-mdpi")
class ActivityEditLifetimeTest {
    @get:Rule val compose = createEmptyComposeRule()

    private val lake = "https://lake.test/"
    private val ridge = "https://ridge.test/"

    private class HeldEdit {
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        val finished = CountDownLatch(1)
    }

    private fun settle(condition: () -> Boolean): Boolean {
        val end = System.nanoTime() + TimeUnit.SECONDS.toNanos(5)
        while (System.nanoTime() < end) {
            shadowOf(Looper.getMainLooper()).idle()
            if (condition()) return true
            Thread.sleep(10)
        }
        return false
    }

    private fun waitForWindow(screen: ActivityController<BrowserActivity>) {
        val owner = screen.get().owner
        compose.waitUntil(10000) {
            shadowOf(Looper.getMainLooper()).idle()
            owner.partitions != null && !owner.busy || owner.failure != null
        }
        assertNull(owner.failure)
        compose.runOnIdle { owner.welcome = false }
    }

    private fun open(): ActivityController<BrowserActivity> {
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        waitForWindow(screen)
        return screen
    }

    private fun ActivityController<BrowserActivity>.root() =
        requireNotNull(get().owner.partitions).root

    /** The rename is in flight. The close and the new folder are only in the queue. */
    private fun queueEdits(state: BrowserState, overlap: Boolean = false): HeldEdit {
        val held = HeldEdit()
        compose.runOnIdle {
            val close = state.core.openUrl(state.side.spaceId, lake).id
            val rename = state.core.openUrl(state.side.spaceId, ridge).id
            state.observe()
            val inFlight = WindowEdit.Rename(state.core, rename, "In flight")
            state.mutate {
                held.entered.countDown()
                try {
                    // Bounded, so teardown that waits for the writer cannot hang the test.
                    check(held.release.await(20, TimeUnit.SECONDS))
                    inFlight.write(this)
                } finally {
                    held.finished.countDown()
                }
            }
            if (overlap) state.action(Action.RENAME, rename, "Older")
            state.closeTab(close)
            state.createFolder("", "Queued folder")
        }
        assertTrue(settle { held.entered.count == 0L })
        assertEquals(listOf(lake, ridge), state.core.sidebar().rows.map { it.url })
        return held
    }

    private fun Session.titles() = sidebar().rows.map { it.title }

    private fun assertEditsAppliedOnce(core: Session, space: String) {
        assertTrue(settle { "Queued folder" in core.titles() })
        val rows = core.workspace(space).rows
        assertEquals("In-flight rename", 1, rows.count { it.title == "In flight" })
        assertEquals("Queued close", 0, rows.count { it.url == lake })
        assertEquals("Queued folder", 1, rows.count { it.folder && it.title == "Queued folder" })
        assertEquals(2, rows.size)

        // One close leaves exactly one undo step.
        assertEquals(lake, core.reopen(space).url)
        assertEquals(1, core.workspace(space).rows.count { it.url == lake })
        assertThrows(LabException.NoClosed::class.java) { core.reopen(space) }
        assertEquals(3, core.workspace(space).rows.size)
    }

    @Test
    fun queuedEditsRunOnceAcrossRecreation() {
        val screen = open()
        var held: HeldEdit? = null
        try {
            val owner = screen.get().owner
            val state = screen.root()
            held = queueEdits(state)
            screen.recreate()
            assertSame(owner, screen.get().owner)
            assertSame(state, screen.root())
            held.release.countDown()
            assertEditsAppliedOnce(state.core, state.side.spaceId)
            assertTrue(state.foreground)
        } finally {
            held?.release?.countDown()
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun queuedEditsRunOnceAfterTheLastActivityIsDestroyed() {
        val first = open()
        val state = first.root()
        val space = state.side.spaceId
        val held = queueEdits(state)
        var second: ActivityController<BrowserActivity>? = null
        try {
            first.pause()
            assertFalse(state.foreground)
            first.stop().destroy()
            assertNull(first.get().owner.partitions)

            // A new window shares the process-wide Session with the old queue.
            second = Robolectric.buildActivity(BrowserActivity::class.java).setup()
            assertEquals(1L, held.finished.count)
            held.release.countDown()
            waitForWindow(second)
            assertNotSame(state, second.root())
            assertSame(state.core, second.root().core)
            assertTrue(second.root().side.rows.any { it.title == "Queued folder" })
            assertTrue(held.finished.await(5, TimeUnit.SECONDS))
            assertEditsAppliedOnce(state.core, space)
            assertTrue("A late edit revived a page in the closed window", state.tabs.isEmpty())
        } finally {
            held.release.countDown()
            second?.pause()?.stop()?.destroy()
        }
    }

    @Test fun overlappingRenameOnTheSameTabWinsWithoutLosingTheClose() = overlap(sameTab = true)

    @Test fun overlappingEditsOnDifferentTabsBothSurvive() = overlap(sameTab = false)

    private fun overlap(sameTab: Boolean) {
        val first = open()
        val old = first.root()
        val core = old.core
        val held = queueEdits(old, overlap = true)
        var second: ActivityController<BrowserActivity>? = null
        try {
            first.pause()
            second = open()
            val next = second.root()
            assertSame(core, next.core)
            val space = next.side.spaceId
            val original = next.side.rows.single { it.url == ridge }.id
            val target = if (sameTab) original else core.openUrl(space, "https://other.test/").id
            compose.runOnIdle {
                next.observe()
                next.action(Action.RENAME, target, "Newer")
            }
            first.stop().destroy()
            assertNull(first.get().owner.partitions)
            assertEquals(1L, held.finished.count)
            held.release.countDown()
            assertTrue(settle { "Newer" in core.titles() && "Queued folder" in core.titles() })
            val rows = core.workspace(space).rows
            assertEquals(if (sameTab) "Newer" else "Older", rows.single { it.id == original }.title)
            assertEquals("Newer", rows.single { it.id == target }.title)
            assertEquals(1, rows.count { it.title == "Queued folder" })
            assertFalse(rows.any { it.url == lake })
            assertEquals(lake, core.reopen(space).url)
            assertThrows(LabException.NoClosed::class.java) { core.reopen(space) }
            assertTrue(old.tabs.isEmpty())
        } finally {
            held.release.countDown()
            if (!first.get().isDestroyed) first.stop().destroy()
            second?.pause()?.stop()?.destroy()
        }
    }

    @Test
    fun finishingAnOlderWindowSkipsEditsForAReleasedSession() {
        val first = open()
        val old = first.root()
        val app = first.get().application as LabApplication
        val held = HeldEdit()
        val path = app.cacheDir.resolve("replacement").path
        Session.openBrowser(path, testStore()).use { replacement ->
            fun names() = replacement.sidebar().spaces.map { it.name }.sorted()
            val initial = names()
            try {
                compose.runOnIdle {
                    old.mutate {
                        held.entered.countDown()
                        held.release.await(20, TimeUnit.SECONDS)
                        held.finished.countDown()
                    }
                    // Creating a Space would also succeed on an unrelated profile.
                    old.createSpace("Stale")
                }
                first.pause().stop()
                try {
                    assertTrue(settle { held.entered.count == 0L })
                    val second = open()
                    try {
                        assertSame(old.core, second.root().core)
                        app.profiles.replace(second.root().core, replacement)
                    } finally {
                        // The newer window releases its previous session in onCleared.
                        second.pause().stop().destroy()
                    }
                    assertThrows(IllegalStateException::class.java) { old.core.sidebar() }
                    assertEquals(1L, held.finished.count)
                } finally {
                    first.destroy()
                }
                assertNull(first.get().owner.partitions)
            } finally {
                held.release.countDown()
            }

            val reopened = open()
            try {
                val fresh = reopened.root()
                assertSame(replacement, fresh.core)
                assertEquals(initial, names())
                compose.runOnIdle { fresh.createSpace("Fresh") }
                assertTrue(settle { "Fresh" in names() })
                assertEquals((initial + "Fresh").sorted(), names())
            } finally {
                reopened.pause().stop().destroy()
            }
        }
    }

    @Test
    fun queuedEditsCannotRunAfterTheProfileLocks() {
        val screen = open()
        val state = screen.root()
        val held = queueEdits(state)
        var destroyed = false
        try {
            screen.pause().stop()
            state.core.lock()
            screen.destroy()
            destroyed = true
            held.release.countDown()
            assertTrue(held.finished.await(5, TimeUnit.SECONDS))
            state.core.unlock()
            val rows = state.core.sidebar().rows
            assertEquals(listOf(lake, ridge), rows.map { it.url })
            assertFalse(rows.any { it.title == "In flight" })
        } finally {
            held.release.countDown()
            if (!destroyed) screen.destroy()
        }
    }
}
