package app.mellownext.lab

import org.junit.Assert.*
import org.junit.Test

class ChromiumLocationTest {
    private val url = "https://one.test/new"
    private val step = "https://one.test/draft?q=2"
    private val review = "https://one.test/draft#review"
    private val requests = NavigationPolicy()
    private val locations = ChromiumLocation(requests, nativeEvents = true)

    private fun load(address: String, get: Boolean, error: Boolean = false) {
        val id = Any()
        requests.start(id, address, true)
        requests.request(address, get)
        locations.completed(address, false, requests.finish(id, address), error)
    }

    @Test
    fun aSameDocumentCommitUsesTheOriginalGetEvenWhileAnotherRequestIsPending() {
        load(url, true)
        locations.started()
        assertEquals(ChromiumLocation.Commit(true, false), locations.visible(url))
        requests.request("https://two.test/payment", false)
        for (next in listOf(step, review, url)) {
            locations.completed(next, true, provenGet = false)
            assertEquals(ChromiumLocation.Commit(true, true), locations.visible(next))
            assertTrue(locations.belongs(url, next))
            assertNull(locations.visible(next))
        }
    }

    @Test
    fun theVisibleUrlCanLeadThePostedViewCallbacks() {
        load(url, true)
        locations.completed(step, true, provenGet = false)
        locations.started()
        assertNull(locations.visible(url))
        assertEquals(ChromiumLocation.Commit(true, false), locations.visible(step))
        assertTrue(locations.belongs(url, step))
        assertFalse(locations.belongs("https://old.test", step))
        locations.completed(review, true, provenGet = false)
        assertEquals(ChromiumLocation.Commit(true, true), locations.visible(review))
        assertFalse(locations.belongs(step, review))
        assertFalse(locations.belongs(url, step))
    }

    @Test
    fun onlyASeparateGetCanLeaveAPost() {
        load(url, false)
        locations.started()
        assertEquals(ChromiumLocation.Commit(false, false), locations.visible(url))
        requests.request(step, true)
        locations.completed(step, true, provenGet = false)
        assertEquals(ChromiumLocation.Commit(false, true), locations.visible(step))
        load(step, true)
        locations.started()
        assertEquals(ChromiumLocation.Commit(true, false), locations.visible(step))
        locations.completed(
            "https://one.test:444/rewrite",
            true,
            provenGet = false,
        )
        assertEquals(
            ChromiumLocation.Commit(false, false),
            locations.visible("https://one.test:444/rewrite"),
        )
    }

    @Test
    fun failureOrUnobservedDocumentCannotPublishAnAddress() {
        load(url, true, error = true)
        assertNull(locations.visible(url))
        locations.completed(url, true, provenGet = false)
        assertEquals(ChromiumLocation.Commit(false, false), locations.visible(url))
        load("file:///private", true)
        assertNull(locations.visible("file:///private"))
    }

    @Test
    fun twoCachedVisitsToTheSameAddressKeepTheirOwnDecisions() {
        val receipt = Any()
        val separate = Any()
        locations.completed(url, false, false, page = receipt)
        locations.completed(step, true, false, page = receipt)
        assertEquals(ChromiumLocation.Commit(false, false), locations.visible(step))
        locations.completed(step, false, true, page = separate)
        assertEquals(ChromiumLocation.Commit(true, false), locations.visible(step))
        locations.completed(step, false, true, page = receipt, traversal = true)
        assertEquals(
            ChromiumLocation.Commit(false, false, restored = true),
            locations.visible(step),
        )
        locations.completed(review, true, true, page = receipt)
        assertEquals(ChromiumLocation.Commit(false, true), locations.visible(review))
        locations.completed(step, false, false, page = separate, traversal = true)
        assertEquals(ChromiumLocation.Commit(true, false, restored = true), locations.visible(step))
    }

    @Test
    fun aRestoredDraftSurvivesAnInlineRewriteWithoutAPageStart() {
        val form = Any()
        val second = Any()
        locations.completed(url, false, true, page = form)
        locations.visible(url)
        locations.completed(step, false, true, page = second)
        locations.visible(step, edited = true)
        locations.completed(url, false, false, page = form, traversal = true)
        locations.completed(review, true, false, page = form)
        assertNull(locations.visible(url))
        assertEquals(
            ChromiumLocation.Commit(true, false, restored = true, edited = true),
            locations.visible(review, failed = true),
        )
        locations.completed(url, true, false, page = form)
        assertEquals(ChromiumLocation.Commit(true, true), locations.visible(url))
        locations.completed(step, false, false, page = second, traversal = true)
        assertEquals(ChromiumLocation.Commit(true, false, restored = true), locations.visible(step))
        locations.completed(url, false, true, page = Any())
        assertNull(locations.visible(url, failed = true))
    }

    @Test
    fun aRestoredPageShowsOnlyTheIconItReceivedWhileDisplayed() {
        val first = Any()
        val second = Any()
        val own = SitePixels(1, 1, ByteArray(4))
        val late = SitePixels(1, 1, ByteArray(4))
        locations.completed(url, false, true, page = first)
        locations.visible(url)
        assertTrue(locations.takesIcon)
        locations.rememberIcon(own)
        locations.rememberIcon(late)
        // The second page's icon is still in flight when the user goes back.
        locations.completed(step, false, true, page = second)
        assertEquals(ChromiumLocation.Commit(true, false), locations.visible(step))
        assertTrue(locations.takesIcon)
        locations.completed(url, false, false, page = first, traversal = true)
        assertEquals(
            ChromiumLocation.Commit(true, false, restored = true, icon = own),
            locations.visible(url),
        )
        assertFalse(locations.takesIcon)
        locations.rememberIcon(late)
        locations.completed(review, true, false, page = first)
        assertEquals(ChromiumLocation.Commit(true, true), locations.visible(review))
        assertFalse(locations.takesIcon)
        locations.completed(step, false, false, page = second, traversal = true)
        assertEquals(ChromiumLocation.Commit(true, false, restored = true), locations.visible(step))
        assertFalse(locations.takesIcon)
        locations.rememberIcon(late)
        locations.completed(review, false, false, page = first, traversal = true)
        assertEquals(
            ChromiumLocation.Commit(true, false, restored = true, icon = own),
            locations.visible(review),
        )
        locations.completed("$url/next", false, true, page = Any())
        assertEquals(ChromiumLocation.Commit(true, false), locations.visible("$url/next"))
        assertTrue(locations.takesIcon)
    }

    @Test
    fun cachedPagesKeepNoMoreIconsThanTheHistoryCacheCanReturn() {
        val keys = List(HISTORY_PAGES + 2) { Any() }
        val icons = keys.map { SitePixels(1, 1, ByteArray(4)) }
        fun restored(index: Int): ChromiumLocation.Commit? {
            locations.completed("$url/$index", false, false, page = keys[index], traversal = true)
            return locations.visible("$url/$index")
        }
        for ((index, key) in keys.withIndex()) {
            locations.completed("$url/$index", false, true, page = key)
            locations.visible("$url/$index")
            locations.rememberIcon(icons[index])
        }
        val large = Any()
        locations.completed("$url/large", false, true, page = large)
        locations.visible("$url/large")
        locations.rememberIcon(SitePixels(65, 64, ByteArray(65 * 64 * 4)))
        assertEquals(ChromiumLocation.Commit(true, false, restored = true), restored(0))
        for (index in 1..keys.lastIndex) {
            assertEquals(
                ChromiumLocation.Commit(true, false, restored = true, icon = icons[index]),
                restored(index),
            )
        }
        locations.completed("$url/large", false, false, page = large, traversal = true)
        assertEquals(
            ChromiumLocation.Commit(true, false, restored = true),
            locations.visible("$url/large"),
        )
    }

    @Test
    fun anEvictedReceiptNeedsANewDeliberateVisit() {
        val receipt = Any()
        locations.completed(url, false, false, page = receipt)
        locations.completed(step, true, false, page = receipt)
        locations.deleted(receipt)
        locations.completed(step, false, true, page = Any())
        assertEquals(ChromiumLocation.Commit(true, false), locations.visible(step))
        locations.completed(step + "#back", false, true, page = Any(), traversal = true)
        assertEquals(ChromiumLocation.Commit(false, false), locations.visible(step + "#back"))
        locations.completed(url, false, true, traversal = true)
        assertEquals(ChromiumLocation.Commit(false, false), locations.visible(url))
        locations.completed(review, false, true, traversal = true)
        assertEquals(ChromiumLocation.Commit(true, false), locations.visible(review))
    }

    @Test
    fun aLateRewriteFromACachedGetCannotChangeTheDisplayedReceipt() {
        val public = Any()
        val receipt = Any()
        locations.completed(url, false, true, page = public)
        locations.completed(step, false, false, page = receipt)
        locations.completed(step, true, false, page = public)
        assertEquals(ChromiumLocation.Commit(false, false), locations.visible(step))
        locations.completed(review, true, false, page = receipt)
        assertEquals(ChromiumLocation.Commit(false, true), locations.visible(review))
        locations.deleted(receipt)
        assertFalse(locations.belongs(step, review))
        assertNull(locations.visible(review))
    }

    @Test
    fun unknownHistoryAfterManyLocalStepsCannotPublishAnUnprovenVisit() {
        repeat(150) { index -> locations.completed("$url/$index", false, false) }
        locations.completed(step, false, true, traversal = true)
        assertEquals(ChromiumLocation.Commit(false, false), locations.visible(step))
        locations.completed(step, false, true, traversal = false)
        assertEquals(ChromiumLocation.Commit(true, false), locations.visible(step))
    }

    @Test
    fun deletedOrMismatchedPagesCannotConferPermission() {
        val item = Any()
        locations.completed(url, false, true, page = item)
        locations.deleted(item)
        locations.completed(url, false, false, page = item, traversal = true)
        assertEquals(ChromiumLocation.Commit(false, false), locations.visible(url))
        locations.completed(url, false, true, page = item)
        val other = "https://other.test/view"
        locations.completed(other, false, false, page = item, traversal = true)
        assertEquals(ChromiumLocation.Commit(false, false), locations.visible(other))
    }

    @Test
    fun aLegacyViewRetainsTheFormButRequiresAnExactRequest() {
        val old = ChromiumLocation(requests, nativeEvents = false)
        requests.request(url, true)
        old.started()
        assertEquals(ChromiumLocation.Commit(true, false), old.visible(url))
        assertEquals(ChromiumLocation.Commit(true, true), old.visible("$url#notes"))
        assertEquals(ChromiumLocation.Commit(false, true), old.visible(step))
        assertEquals(ChromiumLocation.Commit(false, true), old.visible(url))
        old.started()
        requests.request(url, true)
        assertEquals(ChromiumLocation.Commit(false, false), old.visible(url))
        requests.open(url)
        old.started()
        assertEquals(ChromiumLocation.Commit(true, false), old.visible(url))
        old.started()
        assertEquals(ChromiumLocation.Commit(false, false), old.visible(url))
    }
}
