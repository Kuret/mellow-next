package app.mellownext.lab

import java.io.File
import java.util.UUID
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class RestartReceiptTest {
    @get:Rule val folder = TemporaryFolder()

    private fun id() = UUID.randomUUID().toString()

    private val entries =
        Engine.entries.associateWith {
            RestartFixtures((49153 + it.ordinal).toUShort(), id(), id(), id(), id(), id())
        }

    @Test
    fun onlyAnotherProcessCanReadTheTestOnce() = runBlocking {
        val dir = folder.newFolder()
        val first = UUID.randomUUID()
        val record = RestartReceipt(dir, first) { 100 }
        assertEquals(RestartPhase.Empty, record.state())
        record.save(100, entries)
        assertEquals(RestartPhase.Close, RestartReceipt(dir, first) { 101 }.state())
        assertTrue(runCatching { record.claim() }.isFailure)
        val next = RestartReceipt(dir, UUID.randomUUID()) { 200 }
        assertEquals(RestartPhase.Verify, next.state())
        assertEquals(entries, next.claim())
        assertTrue(runCatching { next.claim() }.isFailure)
        assertEquals(RestartPhase.Interrupted, RestartReceipt(dir).state())
    }

    @Test
    fun malformedOrExpiredBatchesCannotStartAnEngine() = runBlocking {
        val dir = folder.newFolder()
        RestartReceipt(dir).save(100, entries)
        for (now in listOf(0L, 1_800_101L)) {
            val restart = RestartReceipt(dir, UUID.randomUUID()) { now }
            assertEquals(RestartPhase.Expired, restart.state())
            assertTrue(runCatching { restart.claim() }.isFailure)
        }
        val record = File(dir, "saved")
        val valid = record.readText()
        val broken =
            listOf(
                valid.replace("49153", "443"),
                valid.replace(entries.getValue(Engine.Gecko).secret, "../../other-profile"),
                valid.replace("Chromium", "Gecko"),
                valid.replaceFirst("1\n", "2\n"),
                valid.replace(
                    entries.getValue(Engine.Gecko).second,
                    entries.getValue(Engine.Gecko).first,
                ),
                valid.take(13),
                "1".repeat(1025),
            )
        for (text in broken) {
            record.writeText(text)
            val receipt = RestartReceipt(dir, UUID.randomUUID()) { 123 }
            assertEquals(RestartPhase.Interrupted, receipt.state())
            assertTrue(runCatching { receipt.claim() }.isFailure)
        }
    }
}
