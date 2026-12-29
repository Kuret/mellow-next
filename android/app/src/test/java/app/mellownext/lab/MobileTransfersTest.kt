package app.mellownext.lab

import app.mellownext.core.*
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class MobileTransfersTest {
    @get:Rule val folder = TemporaryFolder()

    private suspend fun BrowserState.review(tab: String, target: String): AddressMove {
        show(Card.Move, tab)
        transfers.review(tab, target)
        drain()
        assertEquals(Card.ConfirmMove, sheet?.card)
        return requireNotNull(sheet?.move)
    }

    @Test
    fun confirmationMovesOnlyTheAddressAcrossTheBoundaryAndKeepsTheOriginalDraft() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val root = BrowserState(core)
            val spaces = BrowserPartitions(root)
            try {
                spaces.open(null, "Travel", chromium = true)
                val travel = spaces.current
                val partition = requireNotNull(travel.partition)
                spaces.main()
                val url = "https://lake.test/notes?area=north#trip"
                root.open(url)
                root.drain()
                val original = requireNotNull(root.current)
                original.committed(url, true)
                original.finished(true)
                original.userInput()
                val first = root.review(original.id, partition.id)
                assertEquals(url, first.url)
                assertEquals("Travel", first.target.label)
                root.dismiss()
                root.transfers.confirm(first)
                root.drain()
                assertTrue(travel.core.sidebar().rows.isEmpty())
                assertSame(original, root.current)
                val reviewed = root.review(original.id, partition.id)
                root.transfers.confirm(reviewed)
                root.drain()
                assertTrue(root.side.rows.isEmpty())
                assertSame(original, root.current)
                assertTrue(original.recovered && original.edited && original.alive)
                assertTrue(root.recovered.contains(root.selected))
                assertTrue(root.transfers.pending.isEmpty())
                spaces.open(partition.id, "", chromium = true)
                val copy = travel.side.rows.single()
                assertEquals(url, copy.url)
                assertNotEquals(original.id, copy.id)
                assertTrue(travel.tabs.isEmpty())
                val back = travel.review(copy.id, root.side.spaceId)
                assertEquals(SpaceKind.ORDINARY, back.target.kind)
                travel.transfers.confirm(back)
                travel.drain()
                assertTrue(travel.side.rows.isEmpty())
                spaces.main()
                assertEquals(url, root.side.rows.single().url)
                assertEquals(listOf(original), root.tabs.values.toList())
            } finally {
                spaces.close()
            }
        }
        Unit
    }

    @Test
    fun aLocalFormOrStaleNavigationCannotCrossEvenAfterReview() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val root = BrowserState(core)
            try {
                core.createIsolated("Work").use { work ->
                    val target = requireNotNull(work.isolatedId())
                    val address = "https://ridge.test/"
                    root.open(address)
                    root.drain()
                    val original = requireNotNull(root.current)
                    original.committed(address, true)
                    original.finished(true)
                    val request = root.review(original.id, target)
                    original.started()
                    original.committed(address, false)
                    original.finished(true)
                    root.transfers.confirm(request)
                    root.drain()
                    assertEquals(1, root.side.rows.size)
                    assertTrue(work.sidebar().rows.isEmpty())
                    root.show(Card.Move, original.id)
                    root.transfers.review(original.id, target)
                    root.drain()
                    assertNull(root.sheet)
                    original.committed(address, true)
                    original.finished(true)
                    val stale = root.review(original.id, target)
                    core.navigate(original.id, stale.revision, "https://other.test/")
                    root.transfers.confirm(stale)
                    root.drain()
                    assertTrue(work.sidebar().rows.isEmpty())
                    assertEquals("https://other.test/", root.side.rows.single().url)
                }
            } finally {
                root.close()
            }
        }
        Unit
    }
}
