package app.mellownext.lab

import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RuntimeEnvironment

@RunWith(BrowserTestRunner::class)
class AddressEditTest {
    // No writer. Each test decides when to drain the window or hand off its tickets.
    private fun window(test: suspend BrowserState.() -> Unit) {
        val profiles = BrowserProfiles(RuntimeEnvironment.getApplication(), testStore())
        profiles.open().use { core ->
            val state = BrowserState(core)
            state.profileEdits = profiles.edits
            try {
                runBlocking { withTimeout(5_000) { state.test() } }
            } finally {
                state.close()
            }
        }
    }

    @Test
    fun finalCloseSavesBothAddressesWithoutSelectingOrLoadingThem() = window {
        val space = side.spaceId
        val target = core.openUrl(space, "https://old.test/")
        observe()
        show(Card.Address, target.id)
        open("edited.test", target.id)
        show(Card.New)
        openNew("fresh.test", requireNotNull(sheet))
        changeSpace(core.createSpace("Other"))

        finishEdits()
        close()
        requireNotNull(profileEdits).awaitFinished()

        val rows = core.workspace(space).rows
        assertEquals(listOf("edited.test", "fresh.test"), rows.map { it.host })
        assertEquals(target.id, rows.first().id)
        assertTrue(core.preferences().selectedTab.isEmpty())
        assertTrue(tabs.isEmpty())
    }

    @Test
    fun drainingBeforeCloseOpensOnlyOneTab() = window {
        show(Card.New)
        openNew("fresh.test", requireNotNull(sheet))
        drain()
        val id = side.rows.single().id
        assertEquals(id, selected)
        assertNotNull(current)

        finishEdits()
        close()
        requireNotNull(profileEdits).awaitFinished()
        assertEquals(listOf(id), core.sidebar().rows.map { it.id })
    }

    @Test
    fun queuedAddressesCannotOverwriteANewerVisitOrRecreateAClosedTab() = window {
        val first = core.openUrl(side.spaceId, "https://first.test/")
        val second = core.openUrl(side.spaceId, "https://second.test/")
        observe()
        open("stale.test", first.id)
        show(Card.Address, second.id)
        val editor = requireNotNull(sheet)
        open("gone.test", second.id)
        val peer = core.navigate(first.id, first.navigationId, "https://peer.test/")
        core.closeTab(second.id)
        drain()

        assertEquals(editor.copy(hint = "gone.test"), sheet)
        assertNotNull(message)
        assertEquals(peer, core.currentVisit(first.id))
        assertEquals(first.id, side.rows.single().id)
        assertTrue(tabs.isEmpty())
    }
}
