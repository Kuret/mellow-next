package app.mellownext.lab

import app.mellownext.core.Action
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(BrowserTestRunner::class)
@Config(sdk = [35])
class RenameEditTest {
    private fun window(test: suspend BrowserState.() -> Unit) {
        val profiles = BrowserProfiles(RuntimeEnvironment.getApplication(), testStore())
        profiles.open().use { core ->
            val state = BrowserState(core, profiles = false)
            state.profileEdits = profiles.edits
            try {
                // No writer. A rename submitted through the window waits until drain().
                runBlocking { withTimeout(5_000) { state.test() } }
            } finally {
                state.close()
            }
        }
    }

    @Test
    fun queuedTabRenamePreservesAnInterveningTitleAndWarns() = window {
        val id = core.openUrl(side.spaceId, "https://rename.test/").id
        core.perform(Action.RENAME, id, "Original")
        checkPeerRename(id)
    }

    @Test
    fun queuedFolderRenamePreservesAnInterveningTitleAndWarns() = window {
        checkPeerRename(core.perform(Action.NEW_FOLDER, "", "Original"))
    }

    private suspend fun BrowserState.checkPeerRename(id: String) {
        fun title() = core.sidebar().rows.single { it.id == id }.title
        observe()

        action(Action.RENAME, id, "Queued")
        assertEquals("Original", title())
        assertNull(message)

        // A direct Session write stands in for a peer rename already applied by sync.
        core.perform(Action.RENAME, id, "Peer")
        assertEquals("Peer", title())
        drain()

        assertEquals("Peer", title())
        assertEquals("Peer", side.rows.single { it.id == id }.title)
        assertNotNull(message)
    }

    @Test
    fun queuedSpaceRenamePreservesAnInterveningNameAndWarns() = window {
        val id = core.createSpace("Original")
        fun name() = core.sidebar().spaces.single { it.id == id }.name
        observe()

        renameSpace(id, "Queued")
        assertEquals("Original", name())
        assertNull(message)

        core.renameSpace(id, "Peer")
        assertEquals("Peer", name())
        drain()

        assertEquals("Peer", name())
        assertEquals("Peer", side.spaces.single { it.id == id }.name)
        assertNotNull(message)
    }

    @Test
    fun twoLocalRenamesQueuedTogetherSaveInOrder() = window {
        val id = core.openUrl(side.spaceId, "https://rename.test/").id
        fun title() = core.sidebar().rows.single { it.id == id }.title
        observe()

        var between: String? = null
        action(Action.RENAME, id, "First")
        mutate { between = title() }
        action(Action.RENAME, id, "Second")
        drain()

        assertEquals("First", between)
        assertEquals("Second", title())
        assertNull(message)
    }

    @Test
    fun targetRemovedBeforeSubmissionWarnsWithoutBlockingTheNextEdit() = window {
        val id = core.openUrl(side.spaceId, "https://rename.test/").id
        observe()
        core.closeTab(id)
        action(Action.RENAME, id, "Too late")
        assertNotNull(message)

        createSpace("After")
        drain()
        assertEquals("After", side.spaceName)
    }
}
