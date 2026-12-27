package app.mellownext.lab

import org.junit.Assert.*
import org.junit.Test

class ChromiumLocationTest {
    private val url = "https://one.test/new"
    private val step = "https://one.test/draft?q=2"
    private val review = "https://one.test/draft#review"
    private val requests = NavigationPolicy()
    private val locations = ChromiumLocation(requests, nativeEvents = true)

    @Test
    fun aSameDocumentCommitUsesTheOriginalGetEvenWhileAnotherRequestIsPending() {
        requests.request(url, true)
        locations.completed(url, false)
        locations.started()
        assertEquals(ChromiumLocation.Commit(true, false), locations.visible(url))
        requests.request("https://two.test/payment", false)
        for (next in listOf(step, review, url)) {
            locations.completed(next, true)
            assertEquals(ChromiumLocation.Commit(true, true), locations.visible(next))
            assertTrue(locations.belongs(url, next))
            assertNull(locations.visible(next))
        }
    }

    @Test
    fun theVisibleUrlCanLeadThePostedViewCallbacks() {
        requests.request(url, true)
        locations.completed(url, false)
        locations.completed(step, true)
        locations.started()
        assertNull(locations.visible(url))
        assertEquals(ChromiumLocation.Commit(true, false), locations.visible(step))
        assertTrue(locations.belongs(url, step))
        assertFalse(locations.belongs("https://old.test", step))
        locations.completed(review, true)
        assertEquals(ChromiumLocation.Commit(true, true), locations.visible(review))
        assertFalse(locations.belongs(step, review))
        assertFalse(locations.belongs(url, step))
    }

    @Test
    fun onlyASeparateGetCanLeaveAPost() {
        requests.request(url, false)
        locations.completed(url, false)
        locations.started()
        assertEquals(ChromiumLocation.Commit(false, false), locations.visible(url))
        requests.request(step, true)
        locations.completed(step, true)
        assertEquals(ChromiumLocation.Commit(false, true), locations.visible(step))
        locations.completed(step, false)
        locations.started()
        assertEquals(ChromiumLocation.Commit(true, false), locations.visible(step))
        locations.completed("https://one.test:444/rewrite", true)
        assertEquals(
            ChromiumLocation.Commit(false, false),
            locations.visible("https://one.test:444/rewrite"),
        )
    }

    @Test
    fun failureOrUnobservedDocumentCannotPublishAnAddress() {
        requests.request(url, true)
        locations.completed(url, false, error = true)
        assertNull(locations.visible(url))
        locations.completed(url, true)
        assertEquals(ChromiumLocation.Commit(false, false), locations.visible(url))
        locations.completed("file:///private", false)
        assertNull(locations.visible("file:///private"))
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
        assertEquals(ChromiumLocation.Commit(true, false), old.visible(url))
    }
}
