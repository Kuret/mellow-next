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
}
