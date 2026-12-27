package app.mellownext.lab

import app.mellownext.core.*
import java.io.ByteArrayInputStream
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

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

class MobileImportsTest {
    @get:Rule val folder = TemporaryFolder()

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
}
