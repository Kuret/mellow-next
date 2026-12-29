package app.mellownext.lab

import java.io.File
import java.util.UUID
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class StorageRecordsTest {
    @get:Rule val folder = TemporaryFolder()

    private fun sites() = MobileSites(UUID.randomUUID().toString())

    @Test
    fun cleanupRetriesOnlyTheStoresThatTheProviderKeptLoaded() = runBlocking {
        val dir = folder.newFolder()
        val web = sites()
        val gecko = sites()
        val failed = sites()
        val first = StorageRecords(dir)
        // Simulate process death before the first cleanup.
        repeat(2) { first.record(web, Engine.Chromium) }
        first.record(gecko, Engine.Gecko)
        first.record(failed, Engine.Chromium)
        File(dir, "Gecko-1-2-3-4-5").createNewFile()
        File(dir, "other-${web.key}").createNewFile()
        File(dir, "Chromium-${sites().key}").mkdir()
        val flags = mutableMapOf<String, Boolean>()
        StorageRecords(dir).clear { profile, separate ->
            assertNull(flags.put(profile.key, separate))
            assertEquals(separate, profile.webViewPossible)
            if (profile.key == failed.key) throw IllegalStateException()
            !separate
        }
        assertEquals(mapOf(gecko.key to false, web.key to true, failed.key to true), flags)
        val again = StorageRecords(dir)
        assertEquals(setOf(web.key, failed.key), again.pending().map { it.second.key }.toSet())
        again.clear { _, _ -> true }
        assertTrue(again.pending().isEmpty())
        assertEquals(3, dir.listFiles()?.size)
    }

    @Test
    fun cancellationReleasesEveryStoreBeforeTheNextRun() = runBlocking {
        val dir = folder.newFolder()
        val store = StorageRecords(dir)
        val saved = sites()
        val seen = mutableListOf<String>()
        val started = CompletableDeferred<Unit>()
        val job = launch {
            store.use({ profile, _ -> seen.add(profile.key) }) {
                store.record(saved, Engine.Chromium)
                started.complete(Unit)
                awaitCancellation()
            }
        }
        started.await()
        val follow =
            async(start = CoroutineStart.UNDISPATCHED) {
                StorageRecords(dir).use({ _, _ -> error("already removed") }) {
                    assertTrue(store.pending().isEmpty())
                }
            }
        assertFalse(follow.isCompleted)
        job.cancelAndJoin()
        follow.await()
        assertEquals(listOf(saved.key), seen)
    }
}
