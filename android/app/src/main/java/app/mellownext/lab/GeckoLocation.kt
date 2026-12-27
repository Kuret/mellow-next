package app.mellownext.lab

import app.mellownext.core.sameWebOrigin

/**
 * GeckoView sends PageStart for a top-level document and LocationChange for each committed address
 * (including History API calls without PageStart). A method reply from our content script can race
 * those notifications.
 */
internal class GeckoLocation(var typed: String? = null) {
    var current: String? = null
        private set

    var share = false
        private set

    private var initial: String? = null
    private var proof: String? = null

    fun start() {
        initial = null
        current = null
        proof = null
        share = false
    }

    /** Returns true for updates in the same live document. */
    fun move(next: String): Boolean {
        val previous = current
        val inPage = previous != null && sameWebOrigin(previous, next)
        if (!inPage) {
            if (previous != null) proof = null
            initial = next
            share = typed == next || proof == next
        }
        typed = null
        current = next
        return inPage
    }

    /** Returns the current address only if the active document just became shareable. */
    fun verifiedGet(source: String): String? {
        val url = current
        if (url == null) {
            proof = source
            return null
        }
        if (!belongs(source)) return null
        proof = source
        if (share) return null
        share = true
        return url
    }

    fun belongs(source: String) = source == current || source == initial

    fun acceptsIcon(source: String) = source == current && share && proof == source
}
