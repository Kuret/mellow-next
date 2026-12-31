package app.mellownext.lab

import app.mellownext.core.Action
import app.mellownext.core.Session
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(BrowserTestRunner::class)
@Config(sdk = [35])
class HideSessionQueueTest {
    private fun withProfile(test: suspend (BrowserProfiles, Session) -> Unit) = runBlocking {
        val profiles = BrowserProfiles(RuntimeEnvironment.getApplication(), testStore())
        profiles.open().use { core -> test(profiles, core) }
    }

    private fun BrowserProfiles.window() =
        BrowserState(open(), profiles = false).also { it.profileEdits = edits }

    private fun Session.addTab(): String =
        openUrl("", "https://queue.test/").id.also {
            perform(Action.RENAME, it, "Original")
        }

    private fun Session.title(id: String) = sidebar().rows.single { it.id == id }.title

    @Test
    fun acceptedHideSurvivesDestroyBehindAHeldWrite() = withProfile { profiles, core ->
        val id = core.addTab()
        val state = profiles.window()
        val entered = CompletableDeferred<Unit>()
        val release = CountDownLatch(1)
        coroutineScope {
            try {
                state.mutate {
                    entered.complete(Unit)
                    check(release.await(10, TimeUnit.SECONDS))
                    perform(Action.RENAME, id, "Before hide")
                }
                state.start(this)
                withTimeout(5_000) { entered.await() }

                state.hideSession()
                state.finishEdits()
                assertFalse(core.sidebar().locked)
            } finally {
                state.close()
                release.countDown()
            }
        }

        withTimeout(5_000) { profiles.edits.awaitFinished() }
        assertTrue(core.sidebar().locked)
        core.unlock()
        assertEquals("Before hide", core.title(id))
    }

    @Test
    fun editQueuedAfterHideCannotWriteAfterReopening() = withProfile { profiles, core ->
        val id = core.addTab()
        val hiding = profiles.window()
        val other = profiles.window()
        try {
            try {
                hiding.hideSession()
                other.action(Action.RENAME, id, "Stale")
                hiding.finishEdits()
            } finally {
                hiding.close()
            }
            withTimeout(5_000) { profiles.edits.awaitFinished() }
            assertTrue(core.sidebar().locked)

            // Reopen before the other window can observe the locked revision.
            core.unlock()
            withTimeout(5_000) { other.drain() }
            assertEquals("Original", core.title(id))

            other.action(Action.RENAME, id, "Fresh")
            withTimeout(5_000) { other.drain() }
            assertEquals("Fresh", core.title(id))
        } finally {
            other.close()
        }
    }

    @Test
    fun staleRenameEditorSubmittedAfterUnlockDoesNotDropFollowingPostUnlockEdits() =
        withProfile { profiles, core ->
            val first = core.addTab()
            val second = core.addTab()
            val hiding = profiles.window()
            val other = profiles.window()
            try {
                other.observe()
                other.show(Card.Rename, first)
                val staleEditor = requireNotNull(other.sheet)

                try {
                    hiding.hideSession()
                    hiding.finishEdits()
                } finally {
                    hiding.close()
                }
                withTimeout(5_000) { profiles.edits.awaitFinished() }
                assertTrue(core.sidebar().locked)

                // Reopen before the other window observes the locked revision.
                core.unlock()
                other.observe()
                assertSame(staleEditor, other.sheet)

                other.submitRename(staleEditor, "Pre-lock draft")
                other.action(Action.RENAME, second, "After unlock")
                withTimeout(5_000) { other.drain() }

                assertEquals("Original", core.title(first))
                assertEquals("After unlock", core.title(second))
            } finally {
                other.close()
            }
        }
}
