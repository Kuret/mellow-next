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
                    context.erase = { erased++ }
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
    fun clearingProtectedPagesReplacesTheirSharedPrivateContext() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            core.createProtected(core.beginProtected(), "Test phrase for protected browser").use {
                child ->
                val state = BrowserState(child)
                val scope = requireNotNull(state.sitePartition)
                var erasures = 0
                scope.erase = { erasures++ }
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
