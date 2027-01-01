package app.mellownext.lab

import app.mellownext.core.Action
import app.mellownext.core.LabException
import app.mellownext.core.Page
import app.mellownext.core.Session
import java.net.URI
import java.util.UUID
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

internal enum class StorageStep(val slot: UByte, val description: String) {
    First(0u, "First ordinary Space"),
    Another(0u, "Another ordinary Space"),
    Separate(1u, "First isolated Space"),
    Same(1u, "Another tab in the first isolated Space"),
    Second(2u, "Second isolated Space"),
    Return(1u, "Back in the first isolated Space"),
    Unlocked(1u, "First isolated Space after unlocking"),
    Clear(1u, "First isolated Space after clearing site data"),
    Other(2u, "Second isolated Space after clearing the first"),
    Password(3u, "Password-protected Space"),
    PasswordTab(3u, "Another tab in the password-protected Space"),
    PasswordUnlocked(3u, "Password-protected Space after unlocking"),
    PasswordClear(3u, "Password-protected Space after clearing site data"),
    Ordinary(0u, "Back in the ordinary Space"),
    OrdinaryClear(0u, "Ordinary Space after clearing site data"),
    Last(2u, "Second isolated Space after clearing ordinary site data"),
}

internal val restartVisits =
    listOf(
        StorageStep.First,
        StorageStep.Another,
        StorageStep.Separate,
        StorageStep.Second,
        StorageStep.Password,
    )

internal data class RestartFixtures(
    val port: UShort,
    val ordinary: String,
    val another: String,
    val first: String,
    val second: String,
    val secret: String,
) {
    val spaces
        get() = listOf(ordinary, another, first, second, secret)

    init {
        require(port.toInt() >= 1024)
        require(spaces.distinct().size == 5 && spaces.all { UUID.fromString(it).toString() == it })
    }
}

/**
 * Use one origin for every Space. The JVM checks the actual profile choices. On a device the site
 * also checks cookies, local storage and IndexedDB through each real renderer.
 */
internal class StorageTrial(
    private val session: Session,
    private val engine: Engine,
    private val erase: suspend (MobileSites, Boolean) -> Boolean,
    private val onVisit: (StorageStep) -> Unit = {},
    private val record: suspend (MobileSites, Engine) -> Unit = { _, _ -> },
    private val filters: Filters? = null,
    private val stop: suspend (BrowserPartitions) -> Unit = {},
    private val sample: suspend (MobileTab, Page, Boolean) -> Unit,
) {
    private val profiles = engine == Engine.Chromium
    private val root = BrowserState(session, profiles = profiles)
    private val spaces = BrowserPartitions(root, filters = filters)
    private var restartPort: UShort? = null

    private suspend fun visit(step: StorageStep, restored: Boolean) {
        onVisit(step)
        val state = spaces.current
        val probe =
            withContext(Dispatchers.IO) {
                val port = restartPort
                if (port == null) session.storagePage(step.slot)
                else
                    try {
                            session.restartPage(step.slot, port)
                        } catch (_: LabException.Profile) {
                            throw StorageFailure(StorageIssue.Origin)
                        }
                        .also {
                            val actual = URI(it.url).port
                            check(
                                actual in 1024..65535 &&
                                    (port.toInt() == 0 || port.toInt() == actual)
                            )
                            restartPort = actual.toUShort()
                        }
            }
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
            // A protected tab deliberately has no public sites handle. The
            // owning Space knows the profile that was actually assigned.
            if (profiles || !state.separate) {
                val sites = checkNotNull(state.sites)
                if (state.separate) check(tab.partition?.profile == sites.webView)
                else check(tab.sites === sites)
                record(sites, engine)
            }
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

    private suspend fun clear(step: StorageStep) {
        val state = spaces.current
        state.clearSites()
        state.drain()
        state.removeRetiredSites(erase)
        visit(step, restored = false)
    }

    // Reopen the same five Spaces, on the same origin. The test visits each page only
    // once before a reload so a first failed read cannot be hidden by a second write.
    suspend fun restart(saved: RestartFixtures?): RestartFixtures {
        restartPort = saved?.port ?: 0u
        try {
            val ordinary = saved?.ordinary ?: root.side.spaceId
            root.changeSpace(ordinary)
            check(root.side.spaceId == ordinary)
            visit(StorageStep.First, restored = saved != null)

            val another =
                saved?.another ?: withContext(Dispatchers.IO) { session.createSpace("Plans") }
            root.changeSpace(another)
            check(root.side.spaceId == another && another != ordinary)
            visit(StorageStep.Another, restored = true)

            val persistent = profiles && saved != null
            val a = isolated(saved?.first)
            visit(StorageStep.Separate, restored = persistent)
            val b = isolated(saved?.second)
            check(a != b)
            visit(StorageStep.Second, restored = persistent)
            val secret = protected(saved?.secret)
            visit(StorageStep.Password, restored = persistent)
            val fixtures =
                RestartFixtures(checkNotNull(restartPort), ordinary, another, a, b, secret)
            check(saved == null || saved == fixtures)
            // Let the lifecycle check pause the active protected Space first.
            if (saved == null) stop(spaces)
            return fixtures
        } finally {
            spaces.close()
        }
    }

    suspend fun run() {
        try {
            visit(StorageStep.First, restored = false)
            val second = withContext(Dispatchers.IO) { session.createSpace("Plans") }
            root.changeSpace(second)
            check(root.side.spaceId == second)
            visit(StorageStep.Another, restored = true)

            val a = isolated()
            visit(StorageStep.Separate, restored = false)
            visit(StorageStep.Same, restored = true)
            val b = isolated()
            check(b != a)
            visit(StorageStep.Second, restored = false)
            isolated(a)
            visit(StorageStep.Return, restored = true)
            spaces.lock(spaces.current)
            isolated(a)
            // Only named WebView profiles should survive an explicit lock.
            visit(StorageStep.Unlocked, restored = profiles)
            clear(StorageStep.Clear)
            isolated(b)
            visit(StorageStep.Other, restored = true)

            val secret = protected()
            visit(StorageStep.Password, restored = false)
            visit(StorageStep.PasswordTab, restored = true)
            spaces.lock(spaces.current)
            check(protected(secret) == secret)
            visit(StorageStep.PasswordUnlocked, restored = profiles)
            clear(StorageStep.PasswordClear)

            spaces.main()
            visit(StorageStep.Ordinary, restored = true)
            clear(StorageStep.OrdinaryClear)
            isolated(b)
            visit(StorageStep.Last, restored = true)
        } finally {
            spaces.close()
        }
    }
}
