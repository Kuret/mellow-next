package app.mellownext.lab

import java.io.File
import java.util.UUID
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/**
 * Reserve an unrelated pair of profile names before either engine opens. Only opaque UUIDs enter
 * the cleanup journal. Never erase a live pair.
 */
internal class ComparisonStores(
    private val directory: File,
    private val scope: CoroutineScope,
    private val erase: suspend (MobileSites) -> Boolean,
) {
    private val lock = Mutex()
    private val removals = Mutex()
    private val active = mutableSetOf<String>()

    suspend fun open(): MobileSites = lock.withLock {
        val sites = MobileSites(UUID.randomUUID().toString(), testing = true)
        withContext(Dispatchers.IO) {
            check(directory.isDirectory || directory.mkdirs())
            check(File(directory, sites.key).createNewFile())
        }
        active.add(sites.key)
        sites
    }

    fun retire(sites: MobileSites): Job {
        require(sites.testing)
        return scope.launch {
            removals.withLock {
                if (lock.withLock { active.remove(sites.key) }) clear(sites)
            }
        }
    }

    // WebView can refuse deletion of any profile opened in this process.
    // Retry those on the next launch, along with pairs left after a crash.
    suspend fun reap() = removals.withLock {
        val keys = lock.withLock {
            withContext(Dispatchers.IO) { directory.list().orEmpty() }.filterNot { it in active }
        }
        for (key in keys) {
            if (runCatching { UUID.fromString(key).toString() }.getOrNull() != key) continue
            clear(MobileSites(key, testing = true))
        }
    }

    private suspend fun clear(sites: MobileSites) {
        try {
            if (erase(sites)) withContext(Dispatchers.IO) { File(directory, sites.key).delete() }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            // Keep the marker. Never fall back to a global clear.
        }
    }
}
