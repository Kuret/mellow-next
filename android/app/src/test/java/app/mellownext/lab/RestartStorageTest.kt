package app.mellownext.lab

import java.io.File
import java.util.UUID
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class RestartStorageTest {
    @get:Rule val folder = TemporaryFolder()

    private fun id() = UUID.randomUUID().toString()

    private val saved =
        Engine.entries.associateWith {
            RestartFixtures((48300 + it.ordinal).toUShort(), id(), id(), id(), id(), id())
        }
    private val keys = Engine.entries.associateWith { MobileSites(id()) }
    private val erased = mutableSetOf<String>()

    private fun launch(home: File, process: UUID) =
        RestartStorage(home, RestartReceipt(File(home, "data"), process))

    private suspend fun RestartStorage.start(
        phase: RestartPhase,
        webView: Boolean = true,
        sample: suspend (Engine, File, RestartFixtures?) -> Unit = { _, _, _ -> },
    ) =
        run(phase, { site, _ -> erased.add(site.key) }, { it == Engine.Gecko || webView }) {
            engine,
            directory,
            old,
            records ->
            val marker = File(directory, "fixture")
            if (phase == RestartPhase.Verify) {
                assertEquals(saved.getValue(engine), old)
                assertEquals(engine.name, marker.readText())
            } else {
                assertNull(old)
                assertFalse(marker.exists())
                marker.writeText(engine.name)
            }
            records.record(keys.getValue(engine), engine)
            sample(engine, directory, old)
            saved.getValue(engine)
        }

    @Test
    fun theUserGetsThirtyMinutesAfterTheLastWrite() = runBlocking {
        val dir = folder.newFolder()
        val data = File(dir, "data")
        var now = 100L
        val first = RestartStorage(dir, RestartReceipt(data) { now }) { now }
        first.start(RestartPhase.Empty) { _, _, _ -> now += 60_000L }
        val next = RestartReceipt(data, UUID.randomUUID()) { now }
        now += 1_800_000L
        assertEquals(RestartPhase.Verify, next.state())
        now++
        assertEquals(RestartPhase.Expired, next.state())
    }

    @Test
    fun aRecreatedActivityCannotConsumeOrClearTheFirstRun() = runBlocking {
        val dir = folder.newFolder()
        val process = UUID.randomUUID()
        val first = launch(dir, process)
        assertEquals(RestartPhase.Close, first.start(RestartPhase.Empty))
        val same = launch(dir, process)
        assertEquals(RestartPhase.Close, same.state())
        assertTrue(runCatching { same.start(RestartPhase.Verify) }.isFailure)
        assertTrue(erased.isEmpty())
        val next = launch(dir, UUID.randomUUID())
        assertEquals(RestartPhase.Verify, next.state())
        assertEquals(RestartPhase.Empty, next.start(RestartPhase.Verify))
        assertEquals(keys.values.map { it.key }.toSet(), erased)
        assertFalse(File(dir, "data").exists())
        assertTrue(runCatching { next.start(RestartPhase.Verify) }.isFailure)
    }

    @Test
    fun aMissingProviderCannotReduceTheSetOfTestedEngines() = runBlocking {
        val dir = folder.newFolder()
        launch(dir, UUID.randomUUID()).start(RestartPhase.Empty)
        val next = launch(dir, UUID.randomUUID())
        assertTrue(runCatching { next.start(RestartPhase.Verify, webView = false) }.isFailure)
        assertEquals(RestartPhase.Empty, next.state())
        assertEquals(keys.values.map { it.key }.toSet(), erased)
    }

    @Test
    fun aCancelledVisitCannotBeRetriedAgainstDataItJustWrote() = runBlocking {
        val dir = folder.newFolder()
        launch(dir, UUID.randomUUID()).start(RestartPhase.Empty, webView = false)
        val next = launch(dir, UUID.randomUUID())
        val cut = CompletableDeferred<Unit>()
        val testing = launch {
            next.start(RestartPhase.Verify) { engine, _, _ ->
                assertEquals(Engine.Gecko, engine)
                cut.complete(Unit)
                awaitCancellation()
            }
        }
        withTimeout(5000) { cut.await() }
        testing.cancelAndJoin()
        assertEquals(setOf(keys.getValue(Engine.Gecko).key), erased)
        assertEquals(RestartPhase.Empty, next.state())
        assertFalse(File(dir, "data").exists())
    }
}
