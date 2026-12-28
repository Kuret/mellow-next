package app.mellownext.lab

import app.mellownext.core.*
import java.util.UUID
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.annotation.Config

@RunWith(BrowserTestRunner::class)
@Config(application = StorageTestApplication::class, sdk = [35])
class MobileComparisonTest {
    @get:Rule val folder = TemporaryFolder()

    class Receiver : ComparisonOutput {
        val actions = mutableListOf<ComparisonAction>()
        val queries = mutableListOf<JSONObject>()
        var cancelCount = 0

        override fun deliver(step: ComparisonStep): Boolean {
            actions += step.action
            return true
        }

        override fun cancel() {
            cancelCount++
        }
    }

    private var now = 100L
    private val receivers = List(2) { Receiver() }

    private fun exercise(block: (MobileComparison) -> Unit) {
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.openUrl("", "https://example.test/")
            val row = core.sidebar().rows.single()
            val test = MobileSites(UUID.randomUUID().toString(), testing = true)
            var exits = 0
            val pair =
                MobileComparison(
                    row,
                    Engine.Gecko,
                    test,
                    {
                        assertSame(test, it)
                        exits++
                    },
                    { now },
                )
            pair.pages.forEachIndexed { i, page ->
                page.started()
                page.committed(row.url, true)
                page.finished(true)
                val receiver = receivers[i]
                pair.attach(i, receiver)
                page.comparison!!.connect(receiver) { json ->
                    receiver.queries.add(JSONObject(json))
                }
            }
            assertTrue(pair.ready)
            block(pair)
            pair.close()
            pair.close()
            assertEquals(1, exits)
            assertTrue(pair.pages.none { it.alive })
            assertEquals(start, core.currentVisit(start.id))
            assertTrue(core.recent().isEmpty())
            assertEquals(1, core.sidebar().rows.size)
        }
    }

    private fun MobileComparison.reply(i: Int, fail: String? = null) {
        val q = receivers[i].queries.removeAt(0)
        val at = q.getJSONObject("at")
        val id = q.getLong("id")
        val result =
            if (fail == null)
                """{"Ok":{"at":$at,"target":{"page":[1,2],"node":[3,4],"focus":[5,6],"within":$at,"offset":0}}}"""
            else """{"Err":"$fail"}"""
        pages[i].comparison!!.receive(receivers[i], """{"id":$id,"result":$result}""")
    }

    @Test
    fun queuedGesturesNeedBothChecksAndASwipeGetsAProportionalCorrection() = exercise { pair ->
        val sequence =
            listOf(ComparisonAction.PRESS, ComparisonAction.MOVE, ComparisonAction.RELEASE)
        pair.gesture(0, ComparisonAction.PRESS)
        assertTrue(receivers.all { it.queries.isEmpty() })
        sequence.forEach { pair.gesture(1, it) }
        assertEquals(1, receivers[1].queries.size)
        sequence.indices.forEach { i ->
            pair.reply(1)
            assertEquals(i, receivers[1].actions.size)
            pair.reply(0)
        }
        assertTrue(receivers.all { it.actions == sequence })
        pair.afterSwipe(1, 0.2, 0.3, false)
        now += 700
        pair.tick()
        assertEquals("AlignY", receivers[1].queries.single().getString("purpose"))
        pair.reply(1)
        pair.reply(0)
        pair.link(0)
        pair.gesture(0, ComparisonAction.TAB)
        pair.reply(0)
        pair.reply(1)
        assertTrue(receivers.all { it.actions.last() == ComparisonAction.TAB })
    }

    @Test
    fun aMismatchBeforePressNeverSilentlyLetsOneClickThrough() = exercise { pair ->
        pair.gesture(1, ComparisonAction.MOVE)
        pair.gesture(1, ComparisonAction.PRESS)
        pair.reply(1)
        pair.reply(0, "Control")
        assertEquals(ComparisonPause.CONTROL, pair.reason)
        assertFalse(pair.separate)
        pair.gesture(1, ComparisonAction.PRESS)
        assertTrue(receivers.all { it.actions.isEmpty() && it.queries.isEmpty() })
        pair.useSeparately()
        assertTrue(pair.separate)
        pair.pages[1].userInput()
        pair.pages[1].committed("https://example.test/other", true)
        pair.link(0)
        assertTrue(pair.separate)
        assertFalse(pair.ready)
    }

    @Test
    fun navigationOrResizeCancelsBothViewsDuringAnActiveGesture() = exercise { pair ->
        pair.gesture(1, ComparisonAction.PRESS)
        pair.reply(1)
        pair.reply(0)
        pair.gesture(1, ComparisonAction.RELEASE)
        pair.reply(1)
        pair.invalidate(0, true)
        pair.reply(0)
        assertEquals(ComparisonPause.LAYOUT, pair.reason)
        assertTrue(
            receivers.all { it.actions == listOf(ComparisonAction.PRESS) && it.cancelCount > 0 }
        )
        pair.link(1)
        pair.pages[0].committed("https://example.test/other", true, true)
        pair.checkAddresses()
        assertEquals(ComparisonPause.PAGE, pair.reason)
        pair.pages[1].committed("https://example.test/other", true, true)
        pair.link(1)
        assertNull(pair.reason)
        pair.pages[1].userInput()
        pair.gesture(1, ComparisonAction.PRESS)
        pair.reply(1, "Sensitive")
        assertEquals(ComparisonPause.SENSITIVE, pair.reason)
        assertFalse(pair.requestClose())
        assertTrue(pair.confirming)
        assertFalse(pair.requestClose())
        assertFalse(pair.confirming)
    }
}
