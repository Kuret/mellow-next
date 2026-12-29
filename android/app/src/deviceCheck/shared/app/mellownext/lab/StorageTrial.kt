package app.mellownext.lab

import app.mellownext.core.Action
import app.mellownext.core.Page
import app.mellownext.core.Session
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * Use one origin for every Space. The JVM checks the actual profile choices. On a device the site
 * also checks cookies, local storage and IndexedDB through each real renderer.
 */
internal class StorageTrial(
    private val session: Session,
    private val engine: Engine,
    private val erase: suspend (MobileSites, Boolean) -> Boolean,
    private val sample: suspend (MobileTab, Page, Boolean) -> Unit,
) {
    private val profiles = engine == Engine.Chromium
    private val root = BrowserState(session, profiles = profiles)
    private val spaces = BrowserPartitions(root)

    private suspend fun visit(restored: Boolean) {
        val state = spaces.current
        val probe = session.page(state.separate)
        val space = state.side.spaceId
        val id =
            withContext(Dispatchers.IO) {
                val visit = state.core.openUrl(space, probe.url)
                state.core.perform(Action.TAB_ENGINE, visit.id, engine.name)
                visit.id
            }
        state.observe()
        state.select(id)
        state.drain()
        val tab = checkNotNull(state.current)
        check(tab.engine == engine && tab.id == id)
        try {
            sample(tab, probe, restored)
        } finally {
            state.closeTab(id, confirm = false)
            state.drain()
        }
        check(!tab.alive && state.current == null)
    }

    private suspend fun isolated(id: String? = null): String {
        spaces.main()
        spaces.open(id, "Field", profiles)
        return checkNotNull(spaces.current.partition).id.also {
            if (id != null) check(it == id)
        }
    }

    private suspend fun protected(id: String? = null): String {
        spaces.main()
        val password = "Field notes for an offline device check"
        val child =
            withContext(Dispatchers.IO) {
                val ticket = session.beginProtected()
                if (id == null) session.createProtected(ticket, password)
                else session.openProtected(ticket, id, password)
            }
        val state = BrowserState(child, profiles = profiles)
        if (!spaces.enterProtected(root, state)) {
            state.closePartition()
            error("The device check could not enter the protected Space.")
        }
        if (id == null) {
            check(state.sites == null)
            if (profiles) {
                state.keepSitesAfterLock(true)
                state.drain()
            }
        }
        check(state.canUseChromium == profiles)
        return checkNotNull(state.sitePartition).id
    }

    private suspend fun clear() {
        val state = spaces.current
        state.clearSites()
        state.drain()
        state.removeRetiredSites(erase)
        visit(restored = false)
    }

    suspend fun run() {
        try {
            visit(restored = false)
            val second = withContext(Dispatchers.IO) { session.createSpace("Plans") }
            root.changeSpace(second)
            check(root.side.spaceId == second)
            visit(restored = true)

            val a = isolated()
            visit(restored = false)
            visit(restored = true)
            val b = isolated()
            check(b != a)
            visit(restored = false)
            isolated(a)
            visit(restored = true)
            spaces.lock(spaces.current)
            isolated(a)
            // Only named WebView profiles should survive an explicit lock.
            visit(restored = profiles)
            clear()
            isolated(b)
            visit(restored = true)

            val secret = protected()
            visit(restored = false)
            visit(restored = true)
            spaces.lock(spaces.current)
            check(protected(secret) == secret)
            visit(restored = profiles)
            clear()

            spaces.main()
            visit(restored = true)
            clear()
            isolated(b)
            visit(restored = true)
        } finally {
            spaces.close()
        }
    }
}
