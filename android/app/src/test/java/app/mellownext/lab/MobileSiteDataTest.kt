package app.mellownext.lab

import app.mellownext.core.*
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class MobileSiteDataTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun protectedSitesRequireBothAnExplicitChoiceAndNamedProfileSupport() {
        Session.open(folder.newFolder().path, null).use { root ->
            val password = "the meadows above a still lake"
            for ((profiles, keep) in listOf(false to true, true to false)) {
                root.createProtected(root.beginProtected(), password).use { child ->
                    val state = newProtectedState(child, profiles, keep)
                    assertNull(state.sites)
                    assertFalse(state.canUseChromium)
                    assertEquals(Engine.Gecko, state.platformEngine)
                    state.close()
                    child.lock()
                }
            }
        }
    }

    @Test
    fun automaticClearAppliesToOneStoreAtReopenWithoutInterruptingThePage() = runBlocking {
        val home = folder.newFolder()
        lateinit var shared: String
        lateinit var isolated: String
        Session.open(home.path, null).use { core ->
            val root = BrowserState(core, profiles = true)
            val spaces = BrowserPartitions(root)
            try {
                root.createSpace("Another")
                root.drain()
                root.open("https://lake.test")
                root.drain()
                val tab = requireNotNull(root.current)
                val before = requireNotNull(root.sites)
                val pending = root.side.pending
                root.chooseSiteInterval(7)
                root.drain()
                assertEquals(7, root.siteDays)
                assertEquals(pending, root.side.pending)
                assertSame(tab, root.current)
                assertSame(before, root.sites)
                assertTrue(tab.alive)
                root.clearSites()
                root.drain()
                assertEquals(7, root.siteDays)
                shared = requireNotNull(root.sites).key
                assertNotEquals(before.key, shared)
                spaces.open(null, "Office", true)
                val child = spaces.current
                isolated = requireNotNull(child.sitePartition).id
                child.chooseSiteInterval(1)
                child.drain()
                assertEquals(1, child.siteDays)
                assertEquals(7, root.siteDays)
                spaces.lock(child)
                spaces.open(isolated, "", true)
                assertEquals(1, spaces.current.siteDays)
            } finally {
                spaces.close()
            }
        }
        Session.open(home.path, null).use { core ->
            val root = BrowserState(core, profiles = true)
            val spaces = BrowserPartitions(root)
            try {
                assertEquals(shared, root.sites?.key)
                assertEquals(7, root.siteDays)
                spaces.open(isolated, "", true)
                assertEquals(1, spaces.current.siteDays)
                spaces.current.chooseSiteInterval(0)
                spaces.current.drain()
                assertEquals(0, spaces.current.siteDays)
                assertEquals(7, root.siteDays)
            } finally {
                spaces.close()
            }
        }
        Unit
    }

    @Test
    fun savedIsolatedProfilesUseThePersistentEngineUnlessThereIsAnOverride() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val root = BrowserState(core, profiles = true)
            val spaces = BrowserPartitions(root)
            try {
                assertEquals(Engine.Chromium, root.localEngine("Inherit"))
                assertEquals(Engine.Chromium, root.localEngine("WebKit"))
                spaces.open(null, "Separate", true)
                val first = spaces.current
                val id = first.sitePartition!!.id
                val profile = first.sites!!.webView
                first.open("https://lake.test/consent")
                first.drain()
                val tab = first.current!!
                assertEquals("Inherit", first.row!!.requested)
                assertEquals(Engine.Chromium, tab.engine)
                assertEquals(profile, tab.partition!!.profile)
                first.open("https://lake.test/report")
                first.drain()
                assertSame(tab.partition, first.current!!.partition)
                assertEquals(Engine.Chromium, first.current!!.engine)
                spaces.lock(first)
                assertTrue(tab.partition.workers.blocked)
                spaces.open(id, "", true)
                val child = spaces.current
                child.select(tab.id)
                val current = child.current!!
                assertEquals(Engine.Chromium, current.engine)
                assertEquals(profile, current.partition!!.profile)
                assertFalse(current.partition.workers.blocked)
                assertNotSame(tab.partition, current.partition)
                assertEquals("Inherit", child.row!!.tabEngine)
                assertEquals("Inherit", child.side.globalEngine)
                assertEquals("Inherit", child.side.spaceEngine)
                core.perform(Action.GLOBAL_ENGINE, "", "Gecko")
                child.observe()
                assertSame(current, child.current)
                child.open("https://lake.test/global")
                child.drain()
                assertEquals(Engine.Gecko, child.current!!.engine)
                assertEquals(child.sitePartition!!.context, child.current!!.privateContext)
                child.core.perform(Action.SPACE_ENGINE, child.side.spaceId, "Chromium")
                child.observe()
                child.open("https://lake.test/space")
                child.drain()
                assertEquals(Engine.Chromium, child.current!!.engine)
                val explicit = child.core.openUrl("", "https://lake.test/tab").id
                child.core.perform(Action.TAB_ENGINE, explicit, "Gecko")
                child.observe()
                child.select(explicit)
                assertEquals(Engine.Gecko, child.current!!.engine)
                assertEquals(child.sitePartition!!.context, child.current!!.privateContext)
                assertNotEquals(root.sites!!.webView, profile)
            } finally {
                spaces.close()
            }
        }
        Unit
    }

    @Test
    fun ordinarySpacesShareOneStoreWhileAnIsolatedResetLeavesThemAndItsSiblingsAlone() =
        runBlocking {
            Session.open(folder.newFolder().path, null).use { core ->
                val root = BrowserState(core, profiles = true)
                val spaces = BrowserPartitions(root)
                try {
                    root.open("https://lake.test")
                    root.drain()
                    val tab = requireNotNull(root.current)
                    val regular = requireNotNull(root.sites)
                    root.createSpace("Another")
                    root.drain()
                    root.open("https://ridge.test")
                    root.drain()
                    val other = requireNotNull(root.current)
                    assertSame(regular, tab.sites)
                    assertSame(regular, other.sites)
                    spaces.open(null, "Separate", true)
                    val isolated = spaces.current
                    val old = requireNotNull(isolated.sites)
                    val context = requireNotNull(isolated.sitePartition)
                    var erased = 0
                    context.keepGecko { AutoCloseable { erased++ } }
                    isolated.open("https://office.test")
                    isolated.drain()
                    val page = requireNotNull(isolated.current)
                    assertSame(old, page.sites)
                    spaces.main()
                    spaces.open(null, "Another isolated Space", true)
                    val sibling = spaces.current
                    val untouched = requireNotNull(sibling.sites)
                    sibling.open("https://work.test")
                    sibling.drain()
                    val work = requireNotNull(sibling.current)
                    spaces.main()
                    spaces.open(context.id, "", true)
                    assertNotEquals(old.webView, regular.webView)
                    assertNotEquals(old.webView, untouched.webView)
                    isolated.clearSites()
                    isolated.drain()
                    assertFalse(page.alive)
                    assertEquals(1, erased)
                    assertNotEquals(context.context, isolated.sitePartition?.context)
                    assertNotEquals(old.webView, isolated.sites?.webView)
                    assertEquals(listOf(old.key), isolated.core.retiredMobileSites())
                    assertEquals(1, isolated.side.rows.size)
                    assertTrue(isolated.tabs.isEmpty())
                    assertTrue(tab.alive && other.alive && work.alive)
                    assertSame(untouched, sibling.sites)
                    assertSame(regular, root.sites)
                    isolated.removeRetiredSites { _, _ -> false }
                    assertEquals(listOf(old.key), isolated.core.retiredMobileSites())
                    isolated.removeRetiredSites { data, separate ->
                        assertTrue(separate)
                        assertEquals(old.webView, data.webView)
                        true
                    }
                    assertTrue(isolated.core.retiredMobileSites().isEmpty())
                    spaces.main()
                    root.clearSites()
                    root.drain()
                    assertFalse(tab.alive || other.alive)
                    assertTrue(work.alive)
                    root.removeRetiredSites { data, separate ->
                        assertFalse(separate)
                        assertEquals(regular.gecko, data.gecko)
                        true
                    }
                    assertTrue(core.retiredMobileSites().isEmpty())
                } finally {
                    spaces.close()
                }
            }
            Unit
        }

    @Test
    fun savedProtectedProfilesSurviveLockUntilOptOutWithoutGivingPagesOrdinaryAccess() =
        runBlocking {
            Session.open(folder.newFolder().path, null).use { root ->
                val regular = root.mobileSiteId()
                val phrase = "A fresh protected site test"
                lateinit var saved: MobileSites
                lateinit var fresh: MobileSites
                lateinit var tab: String
                root.createProtected(root.beginProtected(), phrase).use { child ->
                    val state = BrowserState(child, profiles = true)
                    assertTrue(state.canChoosePersistence)
                    assertFalse(state.canScheduleClear)
                    assertFalse(state.canUseChromium)
                    tab = child.openUrl("", "https://lake.test/").id
                    child.perform(Action.TAB_ENGINE, tab, "Chromium")
                    state.observe()
                    state.select(tab)
                    val before = requireNotNull(state.current)
                    assertEquals(Engine.Gecko, before.engine)
                    assertNull(before.sites)
                    state.keepSitesAfterLock(true)
                    state.drain()
                    assertFalse(before.alive)
                    assertTrue(state.canUseChromium)
                    assertTrue(state.canScheduleClear)
                    state.chooseSiteInterval(30)
                    state.drain()
                    saved = requireNotNull(state.sites)
                    assertNotEquals(regular, saved.key)
                    state.select(tab)
                    val chromium = requireNotNull(state.current)
                    assertEquals(Engine.Chromium, chromium.engine)
                    assertEquals(saved.webView, chromium.partition?.profile)
                    assertTrue(chromium.partition?.protectedSpace == true)
                    assertNull(chromium.sites)
                    assertNull(chromium.downloads)
                    assertNull(chromium.privateContext)
                    state.open("https://lake.test/other")
                    state.drain()
                    val sibling = requireNotNull(state.current)
                    assertEquals("Inherit", state.row!!.requested)
                    assertEquals(Engine.Chromium, sibling.engine)
                    assertSame(chromium.partition, sibling.partition)
                    assertNull(sibling.sites)
                    val gecko = child.openUrl("", "https://lake.test/another").id
                    child.perform(Action.TAB_ENGINE, gecko, "Gecko")
                    state.observe()
                    state.select(gecko)
                    val other = requireNotNull(state.current)
                    assertEquals(Engine.Gecko, other.engine)
                    assertNotNull(other.privateContext)
                    assertSame(chromium.partition, other.partition)
                    assertNull(other.sites)
                    state.close()
                    child.lock()
                }
                val id = root.protectedSpaces().single().id
                root.openProtected(root.beginProtected(), id, phrase).use { child ->
                    val state = BrowserState(child, profiles = true)
                    assertEquals(saved.webView, state.sites?.webView)
                    assertEquals(30, state.siteDays)
                    state.select(tab)
                    assertEquals(Engine.Chromium, state.current?.engine)
                    state.clearSites()
                    state.drain()
                    fresh = requireNotNull(state.sites)
                    assertNotEquals(saved.webView, fresh.webView)
                    state.close()
                    child.lock()
                }
                root.openProtected(root.beginProtected(), id, phrase).use { child ->
                    // A downgraded provider cannot host this profile. It must
                    // never open an ordinary WebView in its place.
                    val state = BrowserState(child, profiles = false)
                    assertTrue(state.canChoosePersistence)
                    assertFalse(state.canScheduleClear)
                    assertFalse(state.canUseChromium)
                    state.select(tab)
                    assertEquals(Engine.Gecko, state.current?.engine)
                    state.keepSitesAfterLock(false)
                    state.drain()
                    assertNull(state.sites)
                    assertFalse(state.canChoosePersistence)
                    state.keepSitesAfterLock(true)
                    state.drain()
                    assertNull(state.sites)
                    val removed = mutableListOf<String>()
                    state.removeRetiredSites { old, separate ->
                        assertTrue(separate)
                        removed.add(old.webView)
                        true
                    }
                    assertEquals(listOf(saved.webView, fresh.webView), removed)
                    assertTrue(child.retiredMobileSites().isEmpty())
                    assertEquals(regular, root.mobileSiteId())
                    assertTrue(root.sidebar().rows.isEmpty())
                    state.close()
                    child.lock()
                }
            }
            Unit
        }

    @Test
    fun aGeckoOnlyDeviceCanClearSitesRepeatedlyWithoutWaitingForAnAbsentProvider() = runBlocking {
        val path = folder.newFolder().path
        repeat(20) {
            Session.open(path, null).use { core ->
                val state = BrowserState(core, profiles = false)
                val previous = state.sites!!.key
                state.clearSites()
                state.drain()
                assertNotEquals(previous, state.sites?.key)
                state.removeRetiredSites { old, separate ->
                    assertFalse(separate)
                    assertEquals(previous, old.key)
                    !old.webViewPossible
                }
                assertTrue(core.retiredMobileSites().isEmpty())
                state.close()
            }
        }
    }

    @Test
    fun clearingProtectedPagesReplacesTheirSharedPrivateContext() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            core.createProtected(core.beginProtected(), "Test phrase for protected browser").use {
                child ->
                val state = BrowserState(child)
                val scope = requireNotNull(state.sitePartition)
                var erasures = 0
                scope.keepGecko { AutoCloseable { erasures++ } }
                state.open("https://lake.test")
                state.drain()
                val old = requireNotNull(state.current)
                state.clearSites()
                state.drain()
                assertEquals(1, erasures)
                state.select(old.id)
                state.drain()
                val new = requireNotNull(state.current)
                assertFalse(old.alive)
                assertNull(new.sites)
                assertNotEquals(old.privateContext, new.privateContext)
                assertEquals(state.sitePartition?.context, new.privateContext)
                assertTrue(core.sidebar().rows.isEmpty())
                state.close()
                child.lock()
            }
        }
        Unit
    }
}
