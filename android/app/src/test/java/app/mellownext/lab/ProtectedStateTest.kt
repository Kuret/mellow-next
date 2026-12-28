package app.mellownext.lab

import app.mellownext.core.*
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ProtectedStateTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun aLockedSpaceCannotReuseAnOrdinaryRendererOrReceiveAStaleCallback() {
        val phrase = "along a quiet wooded trail"
        Session.open(folder.newFolder().path, null).use { root ->
            val ordinary = BrowserState(root)
            var previousContext: String? = null
            try {
                root.createProtected(root.beginProtected(), phrase).use { child ->
                    val model = BrowserState(child)
                    val one = child.openUrl("", "https://closed-window.test/")
                    child.perform(Action.TAB_ENGINE, one.id, "Chromium")
                    val two = child.openUrl("", "https://private-peer.test/")
                    model.observe()
                    assertTrue(model.protectedSpace)
                    assertTrue(model.tabs.isEmpty())
                    model.select(one.id)
                    val page = requireNotNull(model.current)
                    assertEquals(Engine.Gecko, page.engine)
                    assertEquals("Chromium", model.row?.requested)
                    assertNotNull(page.privateContext)
                    assertNull(page.sites)
                    assertNull(model.comparison(one.id))
                    assertTrue(runCatching { ChromiumPage(page) }.isFailure)
                    model.select(two.id)
                    assertEquals(page.privateContext, model.current?.privateContext)
                    previousContext = page.privateContext
                    assertSame(page.partition, model.current?.partition)
                    var erasures = 0
                    requireNotNull(page.partition).keepGecko { AutoCloseable { erasures++ } }
                    page.committed("https://closed-window.test/", true)
                    page.finished(true)
                    model.show(Card.NewSpace)
                    assertNull(model.sheet)
                    runBlocking { model.drain() }
                    ordinary.observe()
                    assertTrue(ordinary.side.rows.isEmpty())
                    assertTrue(root.recent().isEmpty())
                    assertTrue(root.findTabs("", "closed-window", 8u).isEmpty())
                    assertEquals(0, erasures)
                    assertEquals(page.url, child.recent().single().url)
                    child.lock()
                    model.observe()
                    assertEquals(1, erasures)
                    assertTrue(model.tabs.isEmpty())
                    assertFalse(page.alive)
                    page.userInput()
                    page.openLink("https://stale.test/")
                    page.named(page.url, "Stale title")
                    assertFalse(child.protectedInput())
                    assertTrue(child.sidebar().locked)
                    assertTrue(runCatching { child.unlock() }.isFailure)
                    model.close()
                    assertEquals(1, erasures)
                }
                val id = root.protectedSpaces().single().id
                root.openProtected(root.beginProtected(), id, phrase).use { child ->
                    val reopened = BrowserState(child)
                    assertNotEquals(previousContext, reopened.sitePartition?.context)
                    assertEquals("https://closed-window.test/", child.recent().single().url)
                    reopened.close()
                    assertEquals(2, child.sidebar().rows.size)
                    assertTrue(child.sidebar().rows.none { it.title == "Stale title" })
                    child.lock()
                }
            } finally {
                ordinary.close()
            }
        }
    }
}
