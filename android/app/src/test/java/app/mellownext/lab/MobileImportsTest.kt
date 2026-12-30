package app.mellownext.lab

import android.net.Uri
import app.mellownext.core.*
import java.io.ByteArrayInputStream
import java.io.InputStream
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

internal suspend fun MobileImports.review(source: Uri? = null, open: () -> InputStream?) =
    reviewStreams(listOfNotNull(source), listOf(open))

internal suspend fun MobileImports.reviewPair(
    first: Uri? = null,
    second: Uri? = null,
    openFirst: () -> InputStream?,
    openSecond: () -> InputStream?,
) = reviewStreams(listOfNotNull(first, second), listOf(openFirst, openSecond))

private suspend fun MobileImports.addOpenTabs(
    openFirst: () -> InputStream?,
    openSecond: () -> InputStream?,
) = reviewStreams(emptyList(), listOf(openFirst, openSecond), extend = true)

internal val zenSource =
    """
    {
      "lastCollected":1798329600000,
      "spaces":[{"uuid":"trip","name":"Travel journal"},{"uuid":"hidden","locked":true}],
      "tabs":[
        {"zenSyncId":"tile","zenEssential":true,"entries":[{"url":"https://lake.test/next","title":"West shore"}],
         "_zenPinnedInitialState":{"entry":{"url":"https://lake.test/","title":"Stillwater Lake"}}},
        {"zenSyncId":"a","zenWorkspace":"trip","entries":[{"url":"https://ridge.test/","title":"Marble Ridge"}]},
        {"zenSyncId":"b","zenWorkspace":"hidden","entries":[{"url":"https://private.test/"}]}
      ]
    }
    """
        .trimIndent()

internal val zenOpenTabs =
    """
    {
      "session":{"lastUpdate":1798333200000},
      "windows":[{
        "spaces":[{"uuid":"trip","name":"Travel journal"},{"uuid":"hidden","locked":true}],
        "tabs":[
          {"zenSyncId":"a","zenWorkspace":"trip","entries":[{"url":"https://duplicate.test/","title":"Duplicate"}]},
          {"zenSyncId":"open-1","zenWorkspace":"trip","entries":[{"url":"https://valley.test/","title":"Cedar Valley"}]},
          {"zenSyncId":"open-container","zenWorkspace":"trip","userContextId":4,"entries":[{"url":"https://bench.test/","title":"Bench Notes"}]},
          {"zenSyncId":"open-locked","zenWorkspace":"hidden","entries":[{"url":"https://vault.test/","title":"Field Ledger"}]}
        ]
      }]
    }
    """
        .trimIndent()

class MobileImportsTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun isolatedImportNeedsAFreshReviewAndNeverOpensThePage() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            core.createIsolated("Workshop").use { workshop ->
                val state = BrowserState(workshop)
                val flow = state.imports
                val snapshot =
                    zenSource.replace(
                        "\"zenWorkspace\":\"trip\"",
                        "\"zenWorkspace\":\"trip\",\"userContextId\":4",
                    )
                try {
                    flow.review { snapshot.byteInputStream() }
                    val choices = requireNotNull(flow.report)
                    assertEquals("Workshop", choices.destination)
                    assertEquals("Container 4", choices.sources.single().label)
                    assertFalse(choices.canImport)
                    flow.select(0)
                    assertTrue(state.back())
                    state.drain()
                    assertNull(flow.report)
                    assertThrows(LabException.ZenChanged::class.java) {
                        workshop.selectZenSource(choices.ticket, 0u)
                    }
                    flow.review { snapshot.byteInputStream() }
                    val original = requireNotNull(flow.report).ticket
                    flow.select(0)
                    flow.select(0)
                    state.drain()
                    val chosen = requireNotNull(flow.report)
                    assertNotEquals(original, chosen.ticket)
                    assertEquals("Container 4", chosen.source)
                    assertTrue(chosen.canImport)
                    assertTrue(workshop.sidebar().rows.isEmpty())
                    flow.confirm(emptySet())
                    state.drain()
                    assertEquals("https://ridge.test/", state.side.rows.single { !it.folder }.url)
                    assertTrue(state.tabs.isEmpty())
                    assertTrue(state.side.essentials.isEmpty())
                    assertTrue(core.sidebar().rows.isEmpty())
                    assertNull(core.beforeImport(""))
                    flow.previous()
                    state.drain()
                    assertTrue(requireNotNull(flow.copy).rows.isEmpty())
                    assertTrue(state.back())
                    flow.review { snapshot.byteInputStream() }
                    flow.select(0)
                    state.drain()
                    assertFalse(requireNotNull(flow.report).canImport)
                } finally {
                    state.close()
                }
            }
        }
        Unit
    }

    @Test
    fun streamsWithUnknownSizeCannotOverrunTheBudget() {
        val sample = ByteArray(17001) { (it * 3).toByte() }
        val stream =
            object : ByteArrayInputStream(sample) {
                override fun available() = 0

                override fun read(dst: ByteArray, off: Int, len: Int) =
                    super.read(dst, off, minOf(len, 127))
            }
        assertArrayEquals(sample, readZenBytes(stream, sample.size))
        val smaller = sample.inputStream()
        assertThrows(LabException.ZenSize::class.java) { readZenBytes(smaller, 15300) }
        assertEquals(sample.size - 15301, smaller.available())
    }

    @Test
    fun dismissingAReviewReleasesConsentAndKeepsTheSidebarIntact() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val state = BrowserState(core)
            try {
                state.imports.review { zenSource.byteInputStream() }
                val closed = state.imports.report!!
                assertTrue(state.back())
                assertNull(state.imports.report)
                assertFalse(state.imports.showing)
                assertThrows(LabException.ZenChanged::class.java) {
                    core.confirmZen(closed.ticket, listOf())
                }
                state.imports.review { zenSource.byteInputStream() }
                core.createSpace("Changed")
                state.imports.confirm(emptySet())
                state.drain()
                assertFalse(state.imports.showing)
                assertTrue(state.message!!.contains("Review"))
                assertEquals(2, state.side.spaces.size)
                assertTrue(state.side.essentials.isEmpty())
                state.imports.review { "invalid".byteInputStream() }
                assertFalse(state.imports.showing)
                assertTrue(state.message!!.contains("zen-sessions.jsonlz4"))
            } finally {
                state.close()
            }
        }
    }

    @Test
    fun staleProviderCannotDisplaceANewerReview() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val state = BrowserState(core)
            val gate = CountDownLatch(1)
            val ready = CountDownLatch(1)
            try {
                val slow =
                    launch(start = CoroutineStart.UNDISPATCHED) {
                        state.imports.review {
                            ready.countDown()
                            check(gate.await(8, TimeUnit.SECONDS))
                            zenSource.replace("Travel journal", "Abandoned").byteInputStream()
                        }
                    }
                check(ready.await(5, TimeUnit.SECONDS))
                state.back()
                state.imports.review { zenSource.byteInputStream() }
                val newest = state.imports.report!!
                gate.countDown()
                slow.join()
                state.imports.confirm(setOf(newest.pins.single().tab))
                state.imports.confirm(setOf())
                state.drain()
                assertEquals("Travel journal", state.side.spaceName)
                assertEquals("https://lake.test/next", state.side.essentials.single().url)
                assertTrue(state.tabs.isEmpty())
                assertTrue(state.selected.isEmpty())
                assertTrue(state.revealing)
                state.imports.previous()
                state.drain()
                assertEquals(1, state.imports.copy?.spaces?.size)
                state.imports.delete()
                state.drain()
                assertNull(core.beforeImport(""))
                assertEquals(2, state.side.spaces.size)
            } finally {
                gate.countDown()
                state.close()
            }
        }
    }

    @Test
    fun twoFileReviewWorksInEitherOrderAndPreventsDuplicates(): Unit = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val state = BrowserState(core)
            try {
                state.imports.reviewPair(
                    openFirst = { zenOpenTabs.byteInputStream() },
                    openSecond = { zenSource.byteInputStream() },
                )
                val combined = requireNotNull(state.imports.report)
                assertTrue(combined.canImport)
                assertEquals(2u, combined.tabs)
                assertEquals(1u, combined.openTabs)
                assertEquals(1798333200000uL, combined.openCollectedMs)
                assertTrue(core.sidebar().rows.isEmpty())
                state.imports.confirm(emptySet())
                state.drain()
                val urls = state.side.rows.filter { !it.folder }.map { it.url }
                assertEquals(listOf("https://ridge.test/", "https://valley.test/"), urls)
                assertTrue(state.tabs.isEmpty())

                state.imports.reviewPair(
                    openFirst = { zenSource.byteInputStream() },
                    openSecond = { zenOpenTabs.byteInputStream() },
                )
                val repeat = requireNotNull(state.imports.report)
                assertFalse(repeat.canImport)
                assertEquals(0u, repeat.tabs)
                assertEquals(0u, repeat.openTabs)
                assertEquals(1798333200000uL, repeat.openCollectedMs)
            } finally {
                state.close()
            }
        }
    }

    @Test
    fun failedSecondFileKeepsLiveTicketAndValidSecondReplacesIt(): Unit = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val state = BrowserState(core)
            try {
                state.imports.review { zenSource.byteInputStream() }
                val first = requireNotNull(state.imports.report)
                assertNull(first.openTabs)
                assertEquals(1u, first.tabs)

                state.imports.addOpenTabs(
                    openFirst = { zenSource.byteInputStream() },
                    openSecond = { zenSource.byteInputStream() },
                )
                assertSame(first, state.imports.report)
                assertEquals(ZEN_MISMATCH_MESSAGE, state.message)
                assertFalse(state.imports.adding)

                state.imports.addOpenTabs(
                    openFirst = { zenSource.byteInputStream() },
                    openSecond = { zenOpenTabs.byteInputStream() },
                )
                val merged = requireNotNull(state.imports.report)
                assertNotEquals(first.ticket, merged.ticket)
                assertEquals(2u, merged.tabs)
                assertEquals(1u, merged.openTabs)
                assertEquals(1798333200000uL, merged.openCollectedMs)
                assertThrows(LabException.ZenChanged::class.java) {
                    core.confirmZen(first.ticket, emptyList())
                }
                assertTrue(core.sidebar().rows.isEmpty())

                state.imports.confirm(emptySet())
                state.drain()
                assertEquals(
                    listOf("https://ridge.test/", "https://valley.test/"),
                    state.side.rows.filter { !it.folder }.map { it.url },
                )
            } finally {
                state.close()
            }
        }
    }

    @Test
    fun addingOpenTabsWorksFromEmptyReviewAndIsolatedChooser(): Unit = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val state = BrowserState(core)
            try {
                state.imports.review { zenSource.byteInputStream() }
                state.imports.confirm(emptySet())
                state.drain()

                // First file alone now has nothing new (!canImport && sources.isEmpty -> replacing
                // = null)
                state.imports.review { zenSource.byteInputStream() }
                val empty = requireNotNull(state.imports.report)
                assertFalse(empty.canImport)
                assertTrue(empty.sources.isEmpty())
                state.imports.addOpenTabs(
                    openFirst = { zenSource.byteInputStream() },
                    openSecond = { zenOpenTabs.byteInputStream() },
                )
                val added = requireNotNull(state.imports.report)
                assertTrue(added.canImport)
                assertEquals(1u, added.tabs)
                assertEquals(1u, added.openTabs)
                state.imports.confirm(emptySet())
                state.drain()
                assertEquals(
                    listOf("https://ridge.test/", "https://valley.test/"),
                    state.side.rows.filter { !it.folder }.map { it.url },
                )
            } finally {
                state.close()
            }

            core.createIsolated("Workshop").use { workshop ->
                val isolated = BrowserState(workshop)
                try {
                    // Empty isolated result: first file has no containers, second adds Container 4
                    isolated.imports.review { zenSource.byteInputStream() }
                    val none = requireNotNull(isolated.imports.report)
                    assertTrue(none.sources.isEmpty())
                    assertFalse(none.canImport)

                    isolated.imports.addOpenTabs(
                        openFirst = { zenSource.byteInputStream() },
                        openSecond = { zenSource.byteInputStream() },
                    )
                    assertSame(none, isolated.imports.report)
                    assertEquals(ZEN_MISMATCH_MESSAGE, isolated.message)

                    isolated.imports.addOpenTabs(
                        openFirst = { zenSource.byteInputStream() },
                        openSecond = { zenOpenTabs.byteInputStream() },
                    )
                    val chooser = requireNotNull(isolated.imports.report)
                    assertEquals("Container 4", chooser.sources.single().label)
                    assertNull(chooser.openTabs)
                    isolated.imports.select(0)
                    isolated.drain()
                    val selected = requireNotNull(isolated.imports.report)
                    assertEquals(1u, selected.openTabs)
                    assertEquals(1798333200000uL, selected.openCollectedMs)
                    isolated.imports.confirm(emptySet())
                    isolated.drain()
                    assertEquals(
                        "https://bench.test/",
                        isolated.side.rows.single { !it.folder }.url,
                    )

                    // Live isolated chooser: failed addition keeps chooser ticket usable.
                    val withContainer =
                        zenSource.replace(
                            "\"zenWorkspace\":\"trip\"",
                            "\"zenWorkspace\":\"trip\",\"userContextId\":4",
                        )
                    isolated.imports.review { withContainer.byteInputStream() }
                    val liveChooser = requireNotNull(isolated.imports.report)
                    assertEquals("Container 4", liveChooser.sources.single().label)
                    isolated.imports.addOpenTabs(
                        openFirst = { withContainer.byteInputStream() },
                        openSecond = { withContainer.byteInputStream() },
                    )
                    assertSame(liveChooser, isolated.imports.report)
                    assertEquals(ZEN_MISMATCH_MESSAGE, isolated.message)
                    isolated.imports.select(0)
                    isolated.drain()
                    val preserved = requireNotNull(isolated.imports.report)
                    assertNotEquals(liveChooser.ticket, preserved.ticket)
                    assertEquals("Container 4", preserved.source)
                    assertNull(preserved.openTabs)
                    assertTrue(preserved.canImport)
                } finally {
                    isolated.close()
                }
            }
        }
    }

    @Test
    fun cancellationAndLockWinOverInFlightOpenTabsAddition(): Unit = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val state = BrowserState(core)
            val gate = CountDownLatch(1)
            val ready = CountDownLatch(1)
            try {
                state.imports.review { zenSource.byteInputStream() }
                val first = requireNotNull(state.imports.report)
                val adding =
                    launch(start = CoroutineStart.UNDISPATCHED) {
                        state.imports.addOpenTabs(
                            openFirst = { zenSource.byteInputStream() },
                            openSecond = {
                                ready.countDown()
                                check(gate.await(8, TimeUnit.SECONDS))
                                zenOpenTabs.byteInputStream()
                            },
                        )
                    }
                check(ready.await(5, TimeUnit.SECONDS))
                assertTrue(state.imports.adding)
                assertTrue(state.back())
                assertNull(state.imports.report)
                assertFalse(state.imports.adding)
                gate.countDown()
                adding.join()
                assertNull(state.imports.report)
                assertFalse(state.imports.showing)
                assertThrows(LabException.ZenChanged::class.java) {
                    core.confirmZen(first.ticket, emptyList())
                }
                assertTrue(core.sidebar().rows.isEmpty())

                // Lock during in-flight addition must not preserve the previous review.
                val lockGate = CountDownLatch(1)
                val lockReady = CountDownLatch(1)
                state.imports.review { zenSource.byteInputStream() }
                val beforeLock = requireNotNull(state.imports.report)
                val lockedRun =
                    launch(start = CoroutineStart.UNDISPATCHED) {
                        state.imports.addOpenTabs(
                            openFirst = { zenSource.byteInputStream() },
                            openSecond = {
                                lockReady.countDown()
                                check(lockGate.await(8, TimeUnit.SECONDS))
                                zenOpenTabs.byteInputStream()
                            },
                        )
                    }
                check(lockReady.await(5, TimeUnit.SECONDS))
                core.lock()
                lockGate.countDown()
                lockedRun.join()
                assertNull(state.imports.report)
                assertFalse(state.imports.showing)
                assertFalse(state.imports.adding)
                core.unlock()
                assertThrows(LabException.ZenChanged::class.java) {
                    core.confirmZen(beforeLock.ticket, emptyList())
                }
            } finally {
                gate.countDown()
                state.close()
            }
        }
    }
}
