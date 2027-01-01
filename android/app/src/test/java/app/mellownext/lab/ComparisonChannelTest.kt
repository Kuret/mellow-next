package app.mellownext.lab

import androidx.compose.ui.unit.IntSize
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
class ComparisonChannelTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun onlyTheLivePortCanAnswerTheCurrentQuestionOnce() {
        var changed = 0
        val pipe =
            ComparisonChannel(
                object : ComparisonEvents {
                    override fun changed() {
                        changed++
                    }

                    override fun refused() = fail()
                }
            )
        val old = Any()
        val current = Any()
        val queries = mutableListOf<String>()
        val replies = mutableListOf<String>()
        val first = """{"id":7}"""
        val second = """{"id":4294967295}"""
        assertFalse(pipe.inspect(first, replies::add))
        pipe.connect(old, queries::add)
        assertTrue(pipe.inspect(first, replies::add))
        pipe.connect(current, queries::add)
        pipe.disconnect(old)
        assertEquals(2, changed)
        assertTrue(pipe.ready)
        assertTrue(pipe.inspect(second, replies::add))
        pipe.receive(current, first)
        pipe.receive(old, second)
        pipe.receive(current, " ".repeat(4097) + second)
        assertTrue(replies.isEmpty())
        pipe.receive(current, second)
        pipe.receive(current, second)
        assertEquals(listOf(second), replies)
        assertTrue(pipe.inspect(first, replies::add))
        pipe.cancel()
        pipe.receive(current, first)
        assertEquals(listOf(second), replies)
        assertEquals(listOf(first, second, first), queries)
        pipe.close()
        pipe.connect(old, queries::add)
        assertFalse(pipe.ready)
        assertFalse(pipe.inspect(first, replies::add))
    }

    @Test
    fun viewportRepliesNeverReplaceAnInputCheck() {
        val pipe = ComparisonChannel(object : ComparisonEvents {})
        val page = Any()
        val queries = mutableListOf<String>()
        val answers = mutableListOf<String>()
        assertFalse(pipe.measure())
        pipe.connect(page, queries::add)
        assertTrue(pipe.inspect("""{"id":4294967295}""", answers::add))
        assertTrue(pipe.measure())
        val question = JSONObject(queries.last())
        assertEquals("Viewport", question.getString("purpose"))
        val ticket = question.getString("id")
        fun reply(width: String, height: String) =
            """{"id":"$ticket","viewport":{"width":$width,"height":$height}}"""
        for (invalid in listOf("0", "-1", "65536", "1.5", "\"390\"", "null", "true")) {
            pipe.receive(page, reply(invalid, "844"))
            pipe.receive(page, reply("390", invalid))
        }
        pipe.receive(page, """{"id":"4294967295"}""")
        pipe.receive(page, """{"id":4294967295.9}""")
        pipe.receive(page, " ".repeat(4097) + reply("390", "844"))
        pipe.receive(Any(), reply("390", "844"))
        assertTrue(answers.isEmpty())
        assertNull(pipe.viewport)
        pipe.receive(page, reply("390", "844"))
        pipe.receive(page, reply("721", "461"))
        assertEquals(IntSize(390, 844), pipe.viewport)
        val answer = """{"id":4294967295,"result":{"Err":"Page"}}"""
        pipe.receive(page, answer)
        assertEquals(listOf(answer), answers)
    }

    @Test
    fun oldDimensionsCannotFollowAResizeOrNavigation() {
        val pipe = ComparisonChannel(object : ComparisonEvents {})
        val current = Any()
        val next = Any()
        val queries = mutableListOf<String>()
        pipe.connect(current, queries::add)
        fun measure(): String {
            assertTrue(pipe.measure())
            return JSONObject(queries.last()).getString("id")
        }
        fun reply(id: String) = """{"id":"$id","viewport":{"width":65535,"height":1}}"""
        val before = measure()
        pipe.layoutChanged()
        val after = measure()
        assertNotEquals(before, after)
        pipe.receive(current, reply(before))
        assertNull(pipe.viewport)
        pipe.cancel()
        pipe.receive(current, reply(after))
        assertEquals(IntSize(65535, 1), pipe.viewport)
        val stale = measure()
        pipe.started()
        pipe.receive(current, reply(stale))
        assertNull(pipe.viewport)
        val old = measure()
        pipe.connect(next, queries::add)
        val live = measure()
        pipe.receive(current, reply(live))
        pipe.receive(next, reply(old))
        assertNull(pipe.viewport)
        pipe.receive(next, reply(live))
        assertEquals(IntSize(65535, 1), pipe.viewport)
        pipe.close()
        assertNull(pipe.viewport)
        assertFalse(pipe.measure())
    }

    @Test
    fun onlyAFrameOfTheLivePageCanAnswerAQuestionAboutAFrame() {
        val pipe = ComparisonChannel(object : ComparisonEvents {})
        val page = Any()
        val frame = Any()
        val top = mutableListOf<String>()
        val inner = mutableListOf<String>()
        val answers = mutableListOf<String>()
        pipe.connect(page, top::add)
        pipe.join(frame, inner::add)
        val plain = """{"id":1,"purpose":"Press"}"""
        assertTrue(pipe.inspect(plain, answers::add))
        assertTrue(inner.isEmpty())
        pipe.receive(page, """{"id":1}""")
        val question = """{"id":2,"purpose":"Press","frame":[{"index":0}]}"""
        assertTrue(pipe.inspect(question, answers::add))
        assertEquals(listOf(question), inner)
        pipe.receive(Any(), """{"id":2}""")
        assertEquals(1, answers.size)
        pipe.receive(frame, """{"id":2}""")
        assertEquals(2, answers.size)
        // A frame can't report the size of the page, and leaves with it.
        assertTrue(pipe.measure())
        val ticket = JSONObject(top.last()).getString("id")
        pipe.receive(frame, """{"id":"$ticket","viewport":{"width":1,"height":1}}""")
        assertNull(pipe.viewport)
        pipe.disconnect(page)
        pipe.connect(Any(), top::add)
        assertTrue(pipe.inspect(question, answers::add))
        pipe.receive(frame, """{"id":2}""")
        assertEquals(1, inner.size)
        assertEquals(2, answers.size)
    }

    @Test
    fun aComparisonUsesTheStoreOfItsSpaceButNeverAnIsolatedOne() {
        Session.open(folder.newFolder().path, null).use { core ->
            core.openUrl("", "https://example.test/")
            val row = core.sidebar().rows.single()
            val key = UUID.randomUUID().toString()
            val regular = MobileSites(key)
            val test = MobileSites(key, testing = true)
            assertNotEquals(regular.gecko, test.gecko)
            assertNotEquals(regular.webView, test.webView)
            var refused = 0
            val channel =
                ComparisonChannel(
                    object : ComparisonEvents {
                        override fun refused() {
                            refused++
                        }
                    }
                )
            fun make(
                store: MobileSites?,
                privateId: String? = null,
                partition: MobilePartition? = null,
                pair: ComparisonChannel? = channel,
            ) =
                MobileTab(
                    row,
                    Engine.Gecko,
                    { _, _ -> },
                    { _, _ -> fail() },
                    store,
                    privateId,
                    partition,
                    comparison = pair,
                )
            fun refuse(block: () -> Unit) =
                assertThrows(IllegalArgumentException::class.java) { block() }
            refuse { make(null) }
            refuse { make(regular, "isolated") }
            refuse { make(regular, partition = MobilePartition(key, regular, false)) }
            // The stores of Mellow Checks never hold an ordinary tab.
            refuse { make(test, pair = null) }
            make(test).destroy()
            val live = ComparisonChannel(
                object : ComparisonEvents {
                    override fun refused() {
                        refused++
                    }
                }
            )
            val page = make(regular, pair = live)
            val engine = TestComparisonEngine()
            page.driver = engine
            page.lifecycle(true, true)
            page.started()
            page.committed(row.url, true)
            page.finished(true)
            assertFalse(page.links.offer(row.url))
            assertEquals(0, refused)
            assertNull(page.questions.offer(QuestionKind.Alert, row.url, "Hello") { fail() })
            page.uploads.userGesture()
            assertNull(page.uploads.offer(false) { fail() })
            assertEquals(2, refused)
            // A link that wants a tab of its own opens in the pane itself.
            page.openLink("https://example.test/next")
            page.openLink("intent://example.test")
            assertEquals(listOf("https://example.test/next"), engine.loads)
            page.destroy()
        }
    }
}
