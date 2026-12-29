package app.mellownext.lab

import java.io.File
import java.io.FileOutputStream
import java.util.UUID
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

// An Activity can be recreated while Gecko and the WebView network service are both still warm.
private val instance = UUID.randomUUID()

internal enum class RestartPhase {
    Empty,
    Close,
    Verify,
    Expired,
    Interrupted,
}

/** The local cookie lasts an hour. Allow half of that for the engine checks themselves. */
internal class RestartReceipt(
    private val directory: File,
    private val process: UUID = instance,
    private val now: () -> Long = System::currentTimeMillis,
) {
    private val saved = File(directory, "saved")
    private val active = File(directory, "checking")

    private data class Batch(
        val instance: UUID,
        val started: Long,
        val entries: Map<Engine, RestartFixtures>,
    )

    private fun read(): Batch {
        require(saved.length() in 1..1024)
        val lines = saved.readLines()
        require(lines.size in 4..5 && lines.first() == "1")
        val owner = UUID.fromString(lines[1])
        require(owner.toString() == lines[1])
        val time = lines[2].toLong()
        require(time >= 0)
        val engines = mutableMapOf<Engine, RestartFixtures>()
        for (line in lines.drop(3)) {
            val parts = line.split(' ')
            require(parts.size == 7)
            val engine = Engine.valueOf(parts[0])
            require(engine !in engines)
            engines[engine] =
                RestartFixtures(
                    parts[1].toUShort(),
                    parts[2],
                    parts[3],
                    parts[4],
                    parts[5],
                    parts[6],
                )
        }
        require(Engine.Gecko in engines)
        return Batch(owner, time, engines)
    }

    private fun phase(batch: Batch): RestartPhase =
        when {
            now() - batch.started !in 0L..1_800_000L -> RestartPhase.Expired
            process == batch.instance -> RestartPhase.Close
            else -> RestartPhase.Verify
        }

    suspend fun state(): RestartPhase =
        withContext(Dispatchers.IO) {
            when {
                active.exists() -> RestartPhase.Interrupted
                !saved.exists() -> RestartPhase.Empty
                else ->
                    try {
                        phase(read())
                    } catch (_: Exception) {
                        RestartPhase.Interrupted
                    }
            }
        }

    // Consume a batch before touching a renderer. A failed read of the previous data also
    // writes new cookies. Repeating that visit must never turn a failed check into a pass.
    suspend fun claim(): Map<Engine, RestartFixtures> =
        withContext(Dispatchers.IO) {
            val batch = read()
            check(phase(batch) == RestartPhase.Verify && !active.exists())
            check(saved.renameTo(active))
            batch.entries
        }

    suspend fun save(started: Long, entries: Map<Engine, RestartFixtures>) =
        withContext(Dispatchers.IO) {
            check(directory.isDirectory || directory.mkdirs())
            check(!saved.exists() && !active.exists())
            check(Engine.Gecko in entries)
            val data = buildString {
                appendLine("1")
                appendLine(process)
                appendLine(started)
                for ((engine, fixtures) in entries) {
                    appendLine(
                        "${engine.name} ${fixtures.port} ${fixtures.spaces.joinToString(" ")}"
                    )
                }
            }
            FileOutputStream(active).use {
                it.write(data.toByteArray())
                it.fd.sync()
            }
            check(active.renameTo(saved))
        }
}
