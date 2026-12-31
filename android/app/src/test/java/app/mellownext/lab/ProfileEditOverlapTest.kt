package app.mellownext.lab

import android.os.Looper
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import app.mellownext.core.LinkCommand
import app.mellownext.core.LinkStep
import app.mellownext.core.Session
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(BrowserTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = StorageTestApplication::class, sdk = [35], qualifiers = "w412dp-h880dp-mdpi")
class ProfileEditOverlapTest {
    @get:Rule val compose = createEmptyComposeRule()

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

    /**
     * A stopped overlapping Activity still alive after another Activity replaces and closes its
     * Session must neither stall edits on the new profile nor crash when its delayed write finishes
     * before onDestroy().
     */
    @Test
    fun detachedOverlappingActivityDoesNotStallOrCrashNewProfile() {
        val first = open()
        val old = first.root()
        val app = first.get().application as LabApplication
        val held = HeldEdit()
        val path = app.cacheDir.resolve("replacement-live").path
        Session.openBrowser(path, testStore()).use { replacement ->
            fun names() = replacement.sidebar().spaces.map { it.name }.sorted()
            val initial = names()
            var second: ActivityController<BrowserActivity>? = null
            var reopened: ActivityController<BrowserActivity>? = null
            try {
                compose.runOnIdle {
                    old.mutate {
                        held.entered.countDown()
                        check(held.release.await(20, TimeUnit.SECONDS))
                        held.finished.countDown()
                    }
                    old.createSpace("Stale")
                }
                first.pause().stop()
                assertTrue(settle { held.entered.count == 0L })

                val next = open()
                second = next
                assertSame(old.core, next.root().core)
                app.profiles.replace(next.root().core, replacement)
                next.pause().stop().destroy()
                second = null
                assertThrows(IllegalStateException::class.java) { old.core.sidebar() }

                // first is still alive with held unreleased; edits on replacement must not stall.
                val third = open()
                reopened = third
                val fresh = third.root()
                assertSame(replacement, fresh.core)
                compose.runOnIdle { fresh.createSpace("Fresh") }
                assertTrue(settle { "Fresh" in names() })
                assertEquals((initial + "Fresh").sorted(), names())

                // Delayed write on first finishes before first is destroyed; must not crash
                // observe().
                held.release.countDown()
                assertTrue(held.finished.await(5, TimeUnit.SECONDS))
                assertTrue(settle { true })
                assertEquals((initial + "Fresh").sorted(), names())
            } finally {
                held.release.countDown()
                second?.pause()?.stop()?.destroy()
                reopened?.pause()?.stop()?.destroy()
                if (!first.get().isDestroyed) first.destroy()
            }
        }
    }

    /**
     * When an overlapping Activity is destroyed with a handed-off edit still pending,
     * switchProfile() in the surviving Activity must wait for it before replacing the Session.
     */
    @Test
    fun profileSwitchWaitsForHandedOffEditFromDestroyedActivity() {
        val first = open()
        val owner = first.get().owner
        val held = HeldEdit()
        var second: ActivityController<BrowserActivity>? = null
        try {
            withPersonalRelay(first.get().cacheDir) { secret ->
                compose.runOnIdle { owner.openLink() }
                assertTrue(settle { owner.link?.step == LinkStep.ENTER && !owner.busy })
                compose.runOnIdle {
                    owner.changeLink(requireNotNull(owner.link), LinkCommand.REVIEW, secret)
                }
                assertTrue(settle { owner.link?.step == LinkStep.FIRST && !owner.busy })
                compose.runOnIdle {
                    owner.changeLink(requireNotNull(owner.link), LinkCommand.NEXT, "")
                }
                assertTrue(settle { owner.link == null && !owner.busy })

                val old = first.root()
                assertTrue(old.core.canSwitchProfile())
                val syncedSpace = old.side.spaceId
                compose.runOnIdle {
                    old.mutate {
                        held.entered.countDown()
                        check(held.release.await(20, TimeUnit.SECONDS))
                        held.finished.countDown()
                    }
                    old.createFolder("", "Before switch")
                }
                assertTrue(settle { held.entered.count == 0L })

                first.pause()
                val next = open()
                second = next
                assertSame(old.core, next.root().core)
                first.stop().destroy()

                val nextOwner = next.get().owner
                compose.runOnIdle { nextOwner.switchProfile() }
                assertTrue(settle { nextOwner.busy })
                assertEquals(1L, held.finished.count)

                held.release.countDown()
                assertTrue(settle { !nextOwner.busy && !next.root().side.paired })
                assertNull(nextOwner.failure)

                compose.runOnIdle { nextOwner.switchProfile() }
                assertTrue(settle { !nextOwner.busy && next.root().side.paired })
                assertTrue(
                    next.root().core.workspace(syncedSpace).rows.any {
                        it.folder && it.title == "Before switch"
                    }
                )
            }
        } finally {
            held.release.countDown()
            if (!first.get().isDestroyed) first.pause().stop().destroy()
            second?.pause()?.stop()?.destroy()
        }
    }

    /**
     * A space-scoped edit already released to ProfileEdits before a Space switch still executes on
     * ProfileEdits.scope, so finishEdits() must still track it for awaitFinished().
     */
    @Test
    fun alreadyReleasedSpaceEditIsStillTrackedByAwaitFinishedAfterSpaceSwitch() = runBlocking {
        val profiles = BrowserProfiles(RuntimeEnvironment.getApplication(), testStore())
        profiles.open().use { core ->
            val space = core.sidebar().spaceId
            val other = core.createSpace("Other")
            val tab = core.openUrl(space, "https://track.test/").id
            val state =
                BrowserState(core, profiles = false).also { it.profileEdits = profiles.edits }
            // Hold the previous window's position in the profile writer.
            val blocker = profiles.edits.accept(core, WindowEdit.Rename(core, tab, "Blocker"))
            try {
                state.drain()
                state.createFolder("", "Released before switch")
                // Run through release to the suspension on the preceding edit.
                val writer = async(start = CoroutineStart.UNDISPATCHED) { state.drain() }
                assertFalse(writer.isCompleted)
                state.changeSpace(other)
                state.finishEdits()
                state.close()
                val barrier =
                    async(start = CoroutineStart.UNDISPATCHED) { profiles.edits.awaitFinished() }
                assertFalse(barrier.isCompleted)

                blocker.release(true)
                withTimeout(5_000) {
                    barrier.await()
                    writer.await()
                }
                assertTrue(
                    core.workspace(space).rows.any {
                        it.folder && it.title == "Released before switch"
                    }
                )
            } finally {
                blocker.release(false)
                state.close()
            }
        }
    }
}
