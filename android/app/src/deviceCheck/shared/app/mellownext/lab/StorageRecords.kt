package app.mellownext.lab

import java.io.File
import java.util.UUID
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/**
 * Each file names a profile created by this checks APK. A WebView provider may defer deleting a
 * loaded profile until the next process. Keep the receipt even after the test session goes away.
 */
internal class StorageRecords(private val directory: File) {
    suspend fun record(sites: MobileSites, engine: Engine) =
        withContext(Dispatchers.IO) {
            require(!sites.testing && UUID.fromString(sites.key).toString() == sites.key)
            check(directory.isDirectory || directory.mkdirs())
            val marker = File(directory, "${engine.name}-${sites.key}")
            check(marker.createNewFile() || marker.isFile)
        }

    suspend fun pending(): List<Pair<Engine, MobileSites>> =
        withContext(Dispatchers.IO) {
            directory.listFiles().orEmpty().mapNotNull { marker ->
                if (!marker.isFile) return@mapNotNull null
                val key = marker.name.substringAfter('-', "")
                val engine =
                    Engine.entries.find { it.name == marker.name.substringBefore('-') }
                        ?: return@mapNotNull null
                if (runCatching { UUID.fromString(key).toString() }.getOrNull() != key)
                    return@mapNotNull null
                engine to MobileSites(key, webViewPossible = engine == Engine.Chromium)
            }
        }

    suspend fun clear(erase: suspend (MobileSites, Boolean) -> Boolean) {
        withTimeoutOrNull(12_000) {
            for ((engine, sites) in pending()) {
                try {
                    if (
                        MobileSites.readyToErase(sites.key) &&
                            erase(sites, engine == Engine.Chromium)
                    ) {
                        withContext(Dispatchers.IO) {
                            File(directory, "${engine.name}-${sites.key}").delete()
                        }
                    }
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    // Retry at the next run. Never substitute a process-wide clear.
                } catch (_: LinkageError) {
                    // An engine may be unavailable on this device.
                }
            }
        }
    }

    suspend fun <T> use(
        erase: suspend (MobileSites, Boolean) -> Boolean,
        run: suspend () -> T,
    ): T = runs.withLock {
        clear(erase)
        try {
            run()
        } finally {
            withContext(NonCancellable) { clear(erase) }
        }
    }

    private companion object {
        val runs = Mutex()
    }
}
