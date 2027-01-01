package app.mellownext.lab

import android.net.Uri
import android.webkit.WebResourceRequest
import app.mellownext.core.MobileVerdict
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config

private class Request(
    private val link: String,
    private val main: Boolean = false,
    private val headers: Map<String, String> = emptyMap(),
) : WebResourceRequest {
    override fun getUrl(): Uri = Uri.parse(link)

    override fun isForMainFrame() = main

    override fun isRedirect() = false

    override fun hasGesture() = false

    override fun getMethod() = "GET"

    override fun getRequestHeaders() = headers
}

@RunWith(BrowserTestRunner::class)
@Config(sdk = [35])
class ChromiumFilterTest {
    private val rules = TestFilters({ url, _ -> "/ads/" in url }, { "bad.test" in it })
    private val state = rules.opened()
    private val page = PageFilter(state)
    private val later = mutableListOf<() -> Unit>()
    private val stopped = mutableListOf<String>()
    private val filter = ChromiumFilter(page, Dispatchers.Unconfined, later::add, stopped::add)

    private fun ask(url: String, main: Boolean = false, from: String? = null) =
        filter.intercept(
            Request(url, main, from?.let { mapOf("Referer" to it) } ?: emptyMap())
        )

    private fun report() = later.toList().also { later.clear() }.forEach { it() }

    @Test
    fun nothingPassesBeforeTheRulesAreReadyOrAfterTheSpaceLocked() = runBlocking {
        assertEquals(403, ask("https://lake.test/app.js")?.statusCode)
        assertEquals(403, ask("https://lake.test/", main = true)?.statusCode)
        assertTrue(filter.prepare())
        assertNull(ask("https://lake.test/", main = true))
        assertNull(ask("https://lake.test/app.js"))
        state.value = FilterState.Failed
        assertEquals(403, ask("https://lake.test/app.js")?.statusCode)
        assertTrue(filter.stops("https://lake.test/"))
        rules.ready = false
        state.value = FilterState.Open(rules)
        assertFalse(filter.prepare())
        assertEquals(403, ask("https://lake.test/app.js")?.statusCode)
    }

    @Test
    fun aBlockerThatNeverOpensKeepsThePageClosed() = runBlocking {
        val waiting = PageFilter(MutableStateFlow(FilterState.Opening))
        assertNull(waiting.opened(timeout = 20))
        assertNull(PageFilter().opened())
    }

    @Test
    fun totalsBelongToOneDocumentEvenAtTheSameAddress() = runBlocking {
        filter.prepare()
        val top = "https://lake.test/a"
        ask(top, main = true)
        filter.started(top)
        repeat(3) { ask("https://ad.test/ads/$it.js", from = top) }
        ask("https://cdn.test/ads/x.png", from = top)
        assertEquals("One update for several requests", 1, later.size)
        report()
        assertEquals(4L, page.blocking?.blocked)
        assertEquals(
            listOf(FilterHit("cdn.test", "image", 1), FilterHit("ad.test", "script", 3)),
            page.blocking?.rows,
        )
        // The first requests of the next page come before WebView reports it.
        ask(top, main = true)
        ask("https://ad.test/ads/early.js", from = top)
        filter.started(top)
        report()
        assertEquals(1L, page.blocking?.blocked)
        filter.moved("$top#part")
        ask("https://ad.test/ads/late.js", from = top)
        report()
        assertEquals(2L, page.blocking?.blocked)
    }

    @Test
    fun theSwitchForASiteCoversItsPagesAndNothingElse() = runBlocking {
        filter.prepare()
        rules.setSite("", "https://shop.lake.test/", false, false)
        filter.started("https://www.lake.test/")
        assertEquals(false, page.blocking?.enabled)
        assertNull(ask("https://ad.test/ads/1.js", from = "https://www.lake.test/"))
        // Turning it off for a site says nothing about that site as a third party.
        filter.started("https://river.test/")
        assertEquals(403, ask("https://www.lake.test/ads/1.js", from = "https://river.test/")?.statusCode)
        report()
        assertEquals(true, page.blocking?.enabled)
    }

    @Test
    fun aStoppedPageOpensOnceAfterItWasPermitted() = runBlocking {
        filter.prepare()
        assertEquals(403, ask("https://bad.test/x", main = true)?.statusCode)
        assertEquals(listOf("https://bad.test/x"), stopped)
        filter.permit("https://bad.test/x")
        assertFalse(filter.stops("https://bad.test/x"))
        assertNull(ask("https://bad.test/x", main = true))
        assertTrue(filter.stops("https://bad.test/y"))
        filter.started("https://bad.test/x")
        assertTrue(filter.stops("https://bad.test/x"))
    }

    @Test
    fun aReplacementAnswersInsteadOfTheServer() {
        val answer = MobileVerdict.Replace("text/javascript", "ok()".toByteArray()).response()!!
        assertEquals(200, answer.statusCode)
        assertEquals("text/javascript", answer.mimeType)
        assertEquals("*", answer.responseHeaders["Access-Control-Allow-Origin"])
        assertEquals("ok()", answer.data.readBytes().decodeToString())
        assertNull(MobileVerdict.Rewrite("https://lake.test/").response())
    }

    @Test
    fun theKindComesFromTheHeaderOrTheName() {
        fun kind(link: String, dest: String? = null) =
            Request(link, headers = dest?.let { mapOf("sec-fetch-dest" to it) } ?: emptyMap()).kind()
        assertEquals("script", kind("https://a.test/x", "worker"))
        assertEquals("frame", kind("https://a.test/x.js", "iframe"))
        assertEquals("fetch", kind("https://a.test/x.js", "empty"))
        assertEquals("style", kind("https://a.test/x.css?v=1"))
        assertEquals("other", kind("https://a.test/"))
    }
}
