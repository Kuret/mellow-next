package app.mellownext.lab

import java.io.File
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ComparisonStoresTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun aSlowProviderClearCannotBlockANewComparison() = runBlocking {
        val clearing = CompletableDeferred<Unit>()
        val resume = CompletableDeferred<Unit>()
        val stores =
            ComparisonStores(folder.newFolder(), this) {
                clearing.complete(Unit)
                resume.await()
                true
            }
        val old = stores.open()
        val job = stores.retire(old)
        clearing.await()
        try {
            val fresh = withTimeout(2000) { stores.open() }
            assertNotEquals(old.key, fresh.key)
            // While the old cookies still exist, neither engine may open
            // its old login context for the next comparison.
            assertNotEquals(old.webView, fresh.webView)
            assertNotEquals(old.gecko, fresh.gecko)
        } finally {
            resume.complete(Unit)
            job.join()
        }
    }

    @Test
    fun cleanupSkipsLivePairsAndCanRecoverFromAProviderFailureOrCrash() = runBlocking {
        val journal = folder.newFolder()
        val cleared = mutableListOf<String>()
        val first =
            ComparisonStores(journal, this) {
                assertTrue(it.testing)
                cleared += it.key
                false
            }
        val a = first.open()
        val b = first.open()
        assertTrue(File(journal, a.key).isFile)
        assertNotEquals(a.key, b.key)
        first.reap()
        assertTrue(cleared.isEmpty())
        first.retire(a).join()
        assertTrue(File(journal, a.key).isFile)
        assertEquals(listOf(a.key), cleared)
        assertThrows(IllegalArgumentException::class.java) { first.retire(MobileSites(b.key)) }
        val other = File(journal, "not-a-store")
        other.writeText("leave alone")
        cleared.clear()
        val restart =
            ComparisonStores(journal, this) {
                assertTrue(it.testing)
                cleared += it.key
                true
            }
        restart.reap()
        restart.reap()
        assertEquals(listOf(a.key, b.key).sorted(), cleared.sorted())
        assertEquals("leave alone", other.readText())
        assertEquals(1, journal.listFiles()?.size)
    }
}
