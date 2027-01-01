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

    private class Line {
        val asked = mutableListOf<String>()
    }

    @Test
    fun aWebViewFrameIsTheOneThatHandedInTheWord() {
        val pipe = ComparisonChannel(object : ComparisonEvents {})
        val page = Line()
        val ad = Line()
        val card = Line()
        val answers = mutableListOf<String>()
        pipe.connect(page, page.asked::add)
        pipe.join(ad, ad.asked::add)
        pipe.join(card, card.asked::add)
        fun ask(id: Int, frame: Int? = null): Boolean {
            val path = frame?.let { ""","frame":[{"id":$it}]""" } ?: ""
            return pipe.inspect("""{"id":$id,"purpose":"Press"$path}""", answers::add)
        }
        fun frame(id: Int, word: String) =
            """{"id":$id,"frame":{"id":0},"hello":"$word"}"""
        // The word can arrive before or after the answer that it belongs to.
        for ((id, first) in listOf(1 to true, 2 to false)) {
            assertTrue(ask(id))
            if (first) pipe.receive(card, """{"hello":"w$id"}""")
            pipe.receive(page, frame(id, "w$id"))
            // Nobody else has the word, and the page can't name a frame itself.
            pipe.receive(ad, """{"hello":"guess"}""")
            pipe.receive(page, """{"hello":"w$id"}""")
            if (!first) {
                assertEquals(id - 1, answers.size)
                pipe.receive(card, """{"hello":"w$id"}""")
            }
            assertEquals(2, JSONObject(answers.last()).getJSONObject("frame").getInt("id"))
            assertFalse(JSONObject(answers.last()).has("hello"))
        }
        // The question goes to that frame alone, and only it can answer.
        assertTrue(ask(3, 2))
        assertTrue(ad.asked.isEmpty())
        assertEquals(1, card.asked.size)
        pipe.receive(ad, """{"id":3}""")
        pipe.receive(page, """{"id":3}""")
        assertEquals(2, answers.size)
        pipe.receive(card, """{"id":3}""")
        assertEquals(3, answers.size)
        assertTrue(pipe.holds(3u))
        // It leaves with its document.
        pipe.disconnect(card)
        assertFalse(pipe.holds(3u))
        assertFalse(ask(4, 2))
        assertTrue(pipe.holds(1u))
    }

    @Test
    fun anAnswerCountsForThePageThatGaveItOnly() {
        val pipe = ComparisonChannel(object : ComparisonEvents {})
        val page = Line()
        fun ask(id: Int, path: String = "") =
            pipe.inspect("""{"id":$id,"purpose":"Press"$path}""") {}
        pipe.connect(page, page.asked::add)
        assertFalse(pipe.holds(1u))
        assertTrue(ask(1))
        pipe.receive(page, """{"id":1}""")
        assertTrue(pipe.holds(1u))
        // A navigation that comes to nothing leaves the page in place.
        pipe.leave()
        assertFalse(pipe.holds(1u))
        pipe.stay()
        assertTrue(pipe.holds(1u))
        // A change within the page does too. A new document doesn't, not
        // even at the same address.
        pipe.address("https://example.test/#a", true, true)
        assertTrue(pipe.holds(1u))
        pipe.address("https://example.test/", true, false)
        assertFalse(pipe.holds(1u))
        // GeckoView names its frames itself, and says when one moves on.
        assertTrue(ask(2, ""","frame":[{"id":4}]"""))
        pipe.receive(page, """{"id":2}""")
        assertTrue(pipe.holds(2u))
        pipe.receive(page, """{"moved":4}""")
        assertFalse(pipe.holds(2u))
        assertTrue(ask(3))
        pipe.receive(page, """{"id":3}""")
        pipe.connect(Line()) {}
        assertFalse(pipe.holds(3u))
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
            var linked = false
            val live =
                ComparisonChannel(
                    object : ComparisonEvents {
                        override fun refused() {
                            refused++
                        }

                        override fun followedLink() = linked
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
            // A link that wants a tab of its own opens in the pane itself. A
            // window that no link asked for doesn't.
            page.openLink("https://example.test/form")
            assertEquals(3, refused)
            linked = true
            page.openLink("https://example.test/next")
            page.openLink("intent://example.test")
            assertEquals(listOf("https://example.test/next"), engine.loads)
            page.destroy()
        }
    }
}
