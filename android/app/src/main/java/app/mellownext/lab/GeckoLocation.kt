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
    private var unplaced: ((Boolean) -> Unit)? = null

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
        resolveEdit(true)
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

    /**
     * Returns true if the edit belongs to the active document. Otherwise only the latest sender may
     * retry after the next address. Its URL can't tell a departed document from a new visit to the
     * same address.
     */
    fun edited(source: String, again: (Boolean) -> Unit): Boolean {
        if (belongs(source)) return true
        resolveEdit(false)
        unplaced = again
        return false
    }

    fun close() = resolveEdit(false)

    private fun resolveEdit(retry: Boolean) {
        val answer = unplaced
        unplaced = null
        answer?.invoke(retry)
    }

    fun belongs(source: String) = source == current || source == initial

    fun acceptsIcon(source: String) = source == current && share && proof == source
}
