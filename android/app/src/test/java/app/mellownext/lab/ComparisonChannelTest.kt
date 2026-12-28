package app.mellownext.lab

import app.mellownext.core.*
import java.util.UUID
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
        val pipe = ComparisonChannel({ changed++ }, { fail() })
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
        assertEquals(1, changed)
        assertTrue(pipe.ready)
        assertTrue(pipe.inspect(second, replies::add))
        pipe.receive(current, first)
        pipe.receive(old, second)
        pipe.receive(current, " ".repeat(1025) + second)
        assertTrue(replies.isEmpty())
        pipe.receive(current, second)
        pipe.receive(current, second)
        assertEquals(listOf(second), replies)
        assertTrue(pipe.inspect(first, replies::add))
        pipe.changed()
        pipe.receive(current, first)
        assertEquals(listOf(second), replies)
        assertEquals(listOf(first, second, first), queries)
        pipe.close()
        pipe.connect(old, queries::add)
        assertFalse(pipe.ready)
        assertFalse(pipe.inspect(first, replies::add))
    }

    @Test
    fun aComparisonCannotUseTheSourceProfileOrOfferAPrompt() {
        Session.open(folder.newFolder().path, null).use { core ->
            core.openUrl("", "https://example.test/")
            val row = core.sidebar().rows.single()
            val key = UUID.randomUUID().toString()
            val regular = MobileSites(key)
            val test = MobileSites(key, testing = true)
            assertNotEquals(regular.gecko, test.gecko)
            assertNotEquals(regular.webView, test.webView)
            val blocks = mutableListOf<ComparisonPause>()
            val channel = ComparisonChannel({}, blocks::add)
            fun make(store: MobileSites, privateId: String? = null) =
                MobileTab(
                    row,
                    Engine.Gecko,
                    { _, _ -> },
                    { _, _ -> fail() },
                    store,
                    privateId,
                    comparison = channel,
                )
            assertThrows(IllegalArgumentException::class.java) { make(regular) }
            assertThrows(IllegalArgumentException::class.java) { make(test, "isolated") }
            val page = make(test)
            page.lifecycle(true, true)
            page.started()
            page.committed(row.url, true)
            page.finished(true)
            page.openLink(row.url)
            assertFalse(page.links.offer(row.url))
            assertNull(page.questions.offer(QuestionKind.Alert, row.url, "Hello") { fail() })
            page.uploads.userGesture()
            assertNull(page.uploads.offer(false) { fail() })
            assertEquals(List(4) { ComparisonPause.PROMPT }, blocks)
            page.destroy()
        }
    }
}
