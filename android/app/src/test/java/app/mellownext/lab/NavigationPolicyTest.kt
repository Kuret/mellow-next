package app.mellownext.lab

import org.junit.Assert.*
import org.junit.Test

class NavigationPolicyTest {
    private val source = "https://form.test/start"
    private val middle = "https://other.test/intermediate"
    private val result = "https://other.test/receipt"
    private val policy = NavigationPolicy()

    @Test
    fun onlyAGetProvenAtTheStartCanFollowAChain() {
        for (get in listOf(null, false, true)) {
            val id = Any()
            policy.start(id, source, true)
            if (get != null) policy.request(source, get)
            policy.request(middle, true, redirect = true)
            policy.redirect(id, middle)
            policy.redirect(id, result)
            policy.request(result, true, redirect = true)
            assertEquals(get == true, policy.finish(id, "$result#review"))
            assertFalse(policy.finish(id, result))
        }
    }

    @Test
    fun overlappingMainFrameCallbacksCannotTransferAGetBetweenNavigations() {
        val form = Any()
        val other = Any()
        policy.start(form, source, true)
        policy.request(source, false)
        policy.start(other, middle, true)
        policy.request(middle, true)
        policy.redirect(form, result)
        policy.request(result, true, redirect = true)
        assertFalse(policy.finish(form, result))
        assertTrue(policy.finish(other, middle))
    }

    @Test
    fun lateAndDuplicateCallbacksCannotOverrideAPost() {
        val id = Any()
        policy.start(id, source, true)
        policy.request(source, false)
        policy.request(source, true)
        policy.redirect(id, source)
        policy.request(source, true)
        assertFalse(policy.finish(id, source))
        policy.start(id, source, true)
        policy.redirect(id, result)
        policy.request(source, true)
        assertFalse(policy.finish(id, result))
    }

    @Test
    fun overlappingVisitsToTheSameAddressStayLocalUntilANewVisit() {
        val older = Any()
        val newer = Any()
        policy.start(older, source, true)
        policy.start(newer, "$source#next", true)
        policy.request(source, true)
        assertFalse(policy.finish(older, source))
        assertFalse(policy.finish(newer, source))
        val next = Any()
        policy.start(next, source, true)
        policy.request(source, true)
        assertTrue(policy.finish(next, source))
    }

    @Test
    fun aTypedGetCannotAuthorizeAnotherDocumentOrACommitAtAnUnknownDestination() {
        val id = Any()
        policy.open(source)
        policy.start(id, source, true)
        assertFalse(policy.finish(id, source))
        policy.start(id, source, false)
        assertFalse(policy.finish(id, source))
        policy.open(source)
        policy.start(id, source, false)
        assertFalse(policy.finish(id, result))
        policy.open(source)
        policy.start(id, source, false)
        policy.redirect(id, result)
        assertTrue(policy.finish(id, result))
    }

    @Test
    fun aRejectedDocumentAndItsHistoryStayLocalUntilTheNextGet() {
        val locations = ChromiumLocation(policy, true)
        val post = Any()
        policy.start(post, source, true)
        policy.request(source, false)
        policy.redirect(post, result)
        locations.completed(result, false, policy.finish(post, result))
        assertEquals(ChromiumLocation.Commit(false, false), locations.visible(result))
        val review = "$result?review"
        locations.completed(review, true, false)
        assertEquals(ChromiumLocation.Commit(false, true), locations.visible(review))
        val link = Any()
        policy.start(link, source, true)
        policy.request(source, true)
        policy.redirect(link, middle)
        locations.completed(middle, false, policy.finish(link, middle))
        assertEquals(ChromiumLocation.Commit(true, false), locations.visible(middle))
    }
}
