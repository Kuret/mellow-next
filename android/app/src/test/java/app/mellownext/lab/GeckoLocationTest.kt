package app.mellownext.lab

import org.junit.Assert.*
import org.junit.Test

class GeckoLocationTest {
    private val url = "https://one.test/editor"
    private val review = "https://one.test/2?notes=1"

    @Test
    fun firstDocumentAndSubsequentHistoryHaveDifferentCommitSemantics() {
        val nav = GeckoLocation(url)
        nav.start()
        assertFalse(nav.move(url))
        assertTrue(nav.share)
        assertFalse(nav.acceptsIcon(url))
        assertNull(nav.verifiedGet(url))
        assertTrue(nav.acceptsIcon(url))
        for (next in listOf(review, "$review#notes", url)) {
            assertTrue(nav.move(next))
            assertTrue(nav.share)
            assertTrue(nav.belongs(url))
            assertTrue(nav.belongs(next))
        }
        // A new top-level channel invalidates the proof, even for the same URL.
        nav.start()
        assertFalse(nav.move(url))
        assertFalse(nav.share)
        assertTrue(nav.move(review))
        assertFalse(nav.share)
        assertFalse(nav.acceptsIcon(url))
        assertNull(nav.verifiedGet("https://one.test/previous"))
        assertFalse(nav.share)
    }

    @Test
    fun aGetReplyCanArriveBeforeTheAddressOrAfterAnInlineRewrite() {
        val nav = GeckoLocation()
        nav.start()
        assertNull(nav.verifiedGet(url))
        assertFalse(nav.move(url))
        assertTrue(nav.share)
        nav.start()
        assertFalse(nav.move(url))
        assertTrue(nav.move(review))
        assertFalse(nav.share)
        assertEquals(review, nav.verifiedGet(url))
        assertTrue(nav.share)
        assertFalse(nav.acceptsIcon(url))
        assertFalse(nav.acceptsIcon(review))
        assertNull(nav.verifiedGet(url))
    }

    @Test
    fun aRedirectOrOriginChangeCannotBorrowProofFromTheTypedAddress() {
        val nav = GeckoLocation(url)
        nav.start()
        assertFalse(nav.move(review))
        assertFalse(nav.share)
        assertNull(nav.verifiedGet(url))
        assertEquals(review, nav.verifiedGet(review))
        for (other in
            listOf(
                "https://one.test:444/editor",
                "http://one.test/editor",
                "https://two.test/editor",
            )) {
            assertFalse(nav.move(other))
            assertFalse(nav.share)
            assertNull(nav.verifiedGet(review))
            assertFalse(nav.belongs(url))
            assertFalse(nav.share)
        }
    }

    @Test
    fun anEditBeforeItsAddressIsRequestedAgainOnlyAfterTheMove() {
        val nav = GeckoLocation()
        val elsewhere = "https://one.test/elsewhere"
        nav.start()
        nav.move(elsewhere)
        nav.start()
        var requests = 0
        assertFalse(nav.edited(url) { requests++ })
        assertEquals(0, requests)
        assertFalse(nav.move(url))
        assertEquals(1, requests)
        assertFalse(nav.share)
        assertTrue(nav.edited(url) { fail("The address is known") })
        nav.move(review)
        assertEquals(1, requests)
    }

    @Test
    fun anEditCanArriveBeforeTheStartOfItsRestoredVisit() {
        val nav = GeckoLocation()
        nav.start()
        nav.move("https://one.test/elsewhere")
        var requests = 0
        assertFalse(nav.edited(url) { requests++ })
        nav.start()
        assertEquals(0, requests)
        nav.move(url)
        assertEquals(1, requests)
        assertTrue(nav.edited(url) { fail("The address is known") })
    }

    @Test
    fun aDepartedEditNeverCountsForAnotherVisitToItsAddress() {
        val nav = GeckoLocation()
        nav.start()
        nav.move(url)
        nav.start()
        var accepted = false
        // The departed document can't answer the request, so nothing marks the new visit.
        if (nav.edited(url) {}) accepted = true
        nav.move(url)
        assertFalse(accepted)

        // Even a live document can't place its edit at a different address.
        nav.start()
        assertFalse(nav.edited(url) { accepted = nav.edited(url) {} })
        nav.move("https://two.test/elsewhere")
        assertFalse(accepted)
    }

    @Test
    fun anEditAfterAnInlineRewriteWaitsForThatAddress() {
        val nav = GeckoLocation(url)
        nav.start()
        nav.move(url)
        var requests = 0
        assertFalse(nav.edited(review) { requests++ })
        assertTrue(nav.move(review))
        assertEquals(1, requests)
        assertTrue(nav.edited(review) { fail("The address is known") })
        assertTrue(nav.share)
    }

    @Test
    fun onlyTheLatestWaitingDocumentCanRetryAnEdit() {
        val replies = mutableListOf<Boolean>()
        val nav = GeckoLocation()
        assertFalse(nav.edited(url) { replies.add(it) })
        assertFalse(nav.edited(review) { replies.add(it) })
        assertEquals(listOf(false), replies)
        nav.move(review)
        assertEquals(listOf(false, true), replies)
        nav.start()
        assertFalse(nav.edited(url) { replies.add(it) })
        nav.close()
        nav.move(url)
        assertEquals(listOf(false, true, false), replies)
    }
}
