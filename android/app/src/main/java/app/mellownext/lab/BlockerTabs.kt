package app.mellownext.lab

import androidx.compose.runtime.mutableStateMapOf

internal class BlockerTabs<S : Any>(
    private val isOpen: (S) -> Boolean,
    private val setActive: (S, Boolean) -> Unit,
    private val dismiss: () -> Unit,
) {
    // The browser's page and the native session both change on retry. Only the
    // standalone engine lab registers sessions without a browser page.
    private val owners = mutableStateMapOf<S, MobileTab?>()
    val sessions
        get() = owners.keys

    var active: S? = null
        private set

    fun attach(session: S, owner: MobileTab?) {
        owners[session] = owner
        if (active == null) activate(session)
    }

    fun detach(session: S) {
        owners.remove(session)
        if (active !== session) return
        active = null
        dismiss()
        if (isOpen(session)) setActive(session, false)
        sessions.firstOrNull(isOpen)?.let(::activate)
    }

    fun activate(session: S) {
        if (session !in owners || active === session || !isOpen(session)) return
        dismiss()
        active?.takeIf(isOpen)?.let { setActive(it, false) }
        active = session
        setActive(session, true)
    }

    fun available(session: S): Boolean {
        if (session !in owners || !isOpen(session)) return false
        val page = owners[session] ?: return true
        return page.engine == Engine.Gecko &&
            page.alive &&
            page.visible &&
            page.failure == null &&
            page.privateContext == null &&
            page.partition == null &&
            page.comparison == null
    }

    fun target(page: MobileTab?): S? {
        val session = if (page == null) active else sessions.firstOrNull { owners[it] === page }
        return session?.takeIf { owners[it] === page && available(it) }
    }

    // Opening the sidebar takes focus from the page. A different pane can
    // then be selected without a focus event before the shield is tapped.
    fun select(page: MobileTab?): S? {
        val session = target(page) ?: return null
        if (session === active) setActive(session, true) else activate(session)
        return session
    }
}
