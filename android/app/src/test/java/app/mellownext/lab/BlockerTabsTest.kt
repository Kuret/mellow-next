package app.mellownext.lab

import app.mellownext.core.Session
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class BlockerTabsTest {
    @get:Rule val folder = TemporaryFolder()

    private val closed = mutableSetOf<Any>()
    private val events = mutableListOf<Pair<Any, Boolean>>()
    private var dismissals = 0
    private val tabs =
        BlockerTabs<Any>(
            { it !in closed },
            { s, active -> events.add(s to active) },
            { dismissals++ },
        )

    private fun Session.page(
        comparing: Boolean = false,
        privateContext: String? = null,
    ): MobileTab {
        val page =
            MobileTab(
                sidebar().rows.single(),
                Engine.Gecko,
                { _, _ -> error("Unexpected navigation") },
                { _, _ -> error("Unexpected popup") },
                sites = MobileSites(mobileSiteId(), testing = comparing),
                comparison = if (comparing) ComparisonChannel(object : ComparisonEvents {}) else null,
                privateContext = privateContext,
            )
        page.lifecycle(show = true, select = false)
        return page
    }

    @Test
    fun shieldSelectsTheVisiblePaneEvenWhenTheMenuKeepsKeyboardFocus() {
        Session.open(folder.newFolder().path, null).use { core ->
            core.openUrl("", "https://one.test")
            val first = core.page()
            val second = core.page()
            val a = Any()
            val b = Any()
            tabs.attach(a, first)
            tabs.attach(b, second)
            assertFalse(second.focused)
            assertSame(a, tabs.active)
            assertSame(b, tabs.target(second))
            assertSame(b, tabs.select(second))
            assertEquals(listOf(a to true, a to false, b to true), events)
            assertEquals(2, dismissals)
            assertNull(tabs.select(null))
            assertSame(b, tabs.active)
            second.lifecycle(show = false, select = false)
            assertFalse(tabs.available(b))
            assertNull(tabs.select(second))
            assertSame(a, tabs.select(first))
            assertEquals(3, dismissals)
            first.destroy()
            second.destroy()
        }
    }

    @Test
    fun staleAndReplacementSessionsCannotUseEachOthersControls() {
        Session.open(folder.newFolder().path, null).use { core ->
            core.openUrl("", "https://retry.test")
            val retired = core.page()
            val replacement = core.page()
            val a = Any()
            val b = Any()
            tabs.attach(a, retired)
            tabs.detach(a)
            tabs.attach(b, replacement)
            assertNull(tabs.target(retired))
            assertFalse(tabs.available(a))
            assertSame(b, tabs.select(replacement))
            replacement.failure = "Stopped"
            assertNull(tabs.select(replacement))
            replacement.failure = null
            closed.add(b)
            assertNull(tabs.select(replacement))
            tabs.detach(b)
            assertNull(tabs.active)
            retired.destroy()
            replacement.destroy()
        }
    }

    @Test
    fun privateAndComparisonPagesAreNeverTargetsForExtensionControls() {
        Session.open(folder.newFolder().path, null).use { core ->
            core.openUrl("", "https://one.test")
            val isolated = core.page(privateContext = "private")
            val compare = core.page(comparing = true)
            tabs.attach(Any(), isolated)
            tabs.attach(Any(), compare)
            assertNull(tabs.select(isolated))
            assertNull(tabs.select(compare))
            isolated.destroy()
            compare.destroy()
        }
    }

    @Test
    fun standaloneLabDoesNotNeedBrowserPages() {
        val session = Any()
        tabs.attach(session, null)
        assertSame(session, tabs.select(null))
        tabs.detach(session)
        assertNull(tabs.select(null))
    }
}
