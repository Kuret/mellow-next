package app.mellownext.lab

import app.mellownext.core.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class SiteQuestionsTest {
    @get:Rule val folder = TemporaryFolder()

    private fun runPage(protected: Boolean = false, test: (MobileTab) -> Unit) {
        Session.open(folder.newFolder().path, null).use { core ->
            core.openUrl("", "https://water.example:8443/path")
            val page =
                MobileTab(
                    core.sidebar().rows.single(),
                    Engine.Gecko,
                    { tab, action -> tab.document.action(core) },
                    { _, _ -> error("Unexpected popup") },
                    if (protected) null else MobileSites(core.mobileSiteId()),
                )
            try {
                test(page)
            } finally {
                page.destroy()
            }
        }
    }

    @Test
    fun onlyTheVisibleCommittedPageCanAsk() = runPage { page ->
        val questions = page.questions
        fun offer(origin: String = page.url) =
            questions.offer(QuestionKind.Alert, origin, "Done") {}
        assertNull(offer())
        page.lifecycle(true, true)
        assertNull(offer())
        page.committed(page.url, true)
        assertNull(offer("https://water.example"))
        assertNull(offer("https://water.example:8443@spoof.test"))
        assertNull(offer("about:blank"))
        assertNull(
            questions.offer(QuestionKind.Confirm, page.url, "OK?", checkOrigin = { false }) {}
        )
        val alert = requireNotNull(offer())
        assertEquals("https://water.example:8443", alert.text.origin)
        assertNull(offer())
        assertFalse(questions.answer(alert, "unexpected"))
        assertTrue(questions.answer(alert, ""))
        assertFalse(questions.answer(alert, ""))
        page.lifecycle(true, false)
        assertNull(offer())
        page.lifecycle(true, true)
        page.recover()
        assertNull(offer())
    }

    @Test
    fun protectedPagesDoNotAcceptQuestions() =
        runPage(true) { page ->
            page.lifecycle(true, true)
            page.committed(page.url, true)
            assertNull(page.questions.offer(QuestionKind.Prompt, page.url, "Name") {})
        }

    @Test
    fun cancellationInvalidatesTheCallbackBeforeItCanAskAgain() = runPage { page ->
        page.lifecycle(true, true)
        page.committed(page.url, true)
        val answers = mutableListOf<String?>()
        val q = page.questions
        fun ask() = q.offer(QuestionKind.Prompt, page.url, "Name", "Loch") { answers += it }
        val first = requireNotNull(ask())
        assertFalse(q.answer(first, "x".repeat(4097)))
        assertFalse(q.answer(first, "line\nbreak"))
        assertTrue(q.answer(first, "Düne 💧"))
        val second = requireNotNull(ask())
        page.lifecycle(false, false)
        assertFalse(q.answer(second, "stale"))
        page.lifecycle(true, true)
        assertNull(ask())
        q.userGesture()
        val empty = requireNotNull(ask())
        assertTrue(q.answer(empty, ""))
        val nav = requireNotNull(ask())
        page.started()
        assertFalse(q.answer(nav, "stale"))
        page.committed("https://other.example/", true)
        val close = requireNotNull(ask())
        page.destroy()
        assertFalse(q.answer(close, "stale"))
        assertEquals(listOf("Düne 💧", null, "", null, null), answers)
    }

    @Test
    fun aPageCannotQueueAnEndlessSeriesOfPrompts() = runPage { page ->
        page.lifecycle(true, true)
        page.committed(page.url, true)
        val q = page.questions
        fun ask() = q.offer(QuestionKind.Confirm, page.url, "Again?") {}
        repeat(3) { assertTrue(q.answer(requireNotNull(ask()), "")) }
        assertNull(ask())
        q.userGesture()
        assertNotNull(ask())
        q.cancel()
        assertNull(ask())
    }
}
