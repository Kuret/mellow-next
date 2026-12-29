package app.mellownext.lab

import java.io.File
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/**
 * Only this app's synthetic sessions live below 'data'. Cleanup markers live beside them so a
 * provider's delayed profile deletion survives removal of the temporary session databases.
 */
internal class RestartStorage(
    private val base: File,
    private val receipt: RestartReceipt = RestartReceipt(File(base, "data")),
    private val now: () -> Long = System::currentTimeMillis,
) {
    private val data = File(base, "data")
    private val records = StorageRecords(File(base, "profiles"))

    private suspend fun clear(erase: suspend (MobileSites, Boolean) -> Boolean) {
        withContext(Dispatchers.IO) {
            if (data.exists()) check(data.deleteRecursively())
        }
        records.clear(erase)
    }

    suspend fun state(): RestartPhase = runs.withLock { receipt.state() }

    suspend fun run(
        phase: RestartPhase,
        erase: suspend (MobileSites, Boolean) -> Boolean,
        available: (Engine) -> Boolean,
        trial: suspend (Engine, File, RestartFixtures?, StorageRecords) -> RestartFixtures,
    ): RestartPhase = runs.withLock {
        val verify = phase == RestartPhase.Verify
        check(phase != RestartPhase.Close && receipt.state() == phase)
        val started = now()
        val previous = if (verify) receipt.claim() else emptyMap()
        var keep = false
        try {
            if (!verify) clear(erase)
            val targets = if (verify) previous.keys else Engine.entries.filter(available)
            check(Engine.Gecko in targets)
            val saved = mutableMapOf<Engine, RestartFixtures>()
            for (engine in targets) {
                currentCoroutineContext().ensureActive()
                check(available(engine))
                val directory = File(data, engine.name)
                withContext(Dispatchers.IO) {
                    if (verify) check(directory.isDirectory) else check(directory.mkdirs())
                }
                val result = trial(engine, directory, previous[engine], records)
                if (verify) check(result == previous[engine])
                saved[engine] = result
            }
            currentCoroutineContext().ensureActive()
            if (verify) return@withLock RestartPhase.Empty
            val completed = now()
            check(completed - started in 0L..1_800_000L)
            receipt.save(completed, saved)
            check(receipt.state() == RestartPhase.Close)
            keep = true
            RestartPhase.Close
        } finally {
            if (!keep) withContext(NonCancellable) { clear(erase) }
        }
    }

    private companion object {
        val runs = Mutex()
    }
}
