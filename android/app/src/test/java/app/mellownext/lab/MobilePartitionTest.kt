package app.mellownext.lab

import app.mellownext.core.*
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class MobilePartitionTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun onlyEnteredSpacesJoinTheStripAndLockingOneRetainsTheOtherDrafts() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val root = BrowserState(core, profiles = false)
            val spaces = BrowserPartitions(root)
            try {
                root.open("https://lake.test")
                root.drain()
                val tab = requireNotNull(root.current)
                tab.userInput()
                val first = spaces.spaces().single()
                spaces.open(null, "Field", chromium = false)
                val child = spaces.current
                val field = spaces.spaces().last()
                assertEquals(SpaceKind.ISOLATED, field.kind)
                child.revealing = true
                assertTrue(spaces.choose(child, first))
                assertTrue(root.revealing)
                assertSame(tab, root.current)
                val protected =
                    BrowserState(
                        core.createNamedProtected(
                            core.beginProtected(),
                            "Secret title",
                            "Long and unique test phrase",
                        )
                    )
                assertTrue(spaces.enterProtected(root, protected))
                val last = spaces.spaces().last()
                assertEquals(SpaceKind.PROTECTED, last.kind)
                assertEquals("Protected Space 1", last.label)
                assertEquals(3, spaces.spaces().size)
                assertFalse(spaces.choose(root, field))
                assertTrue(spaces.choose(protected, field))
                spaces.expireProtected(force = true)
                assertSame(child, spaces.current)
                assertFalse(spaces.choose(child, last))
                assertEquals(listOf(first, field), spaces.spaces())
                spaces.lock(child)
                assertEquals(listOf(first), spaces.spaces())
                assertSame(tab, root.current)
                assertFalse(spaces.choose(root, field))
                spaces.open(field.id, "", chromium = false)
                assertNotSame(child, spaces.current)
                assertEquals(field, spaces.spaces().last())
            } finally {
                spaces.close()
            }
        }
        Unit
    }

    @Test
    fun reviewingAnotherSpacesFoldersKeepsTheCurrentDraftAliveUntilConfirmation() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val root = BrowserState(core, profiles = false)
            val spaces = BrowserPartitions(root)
            try {
                root.open("https://lake.test")
                root.drain()
                val draft = requireNotNull(root.current)
                draft.userInput()
                val id = core.createIsolated("Office").use { requireNotNull(it.isolatedId()) }
                val office = requireNotNull(spaces.reviewIsolated(id))
                assertFalse(spaces.spaces().any { it.id == id })
                assertSame(root, spaces.current)
                assertFalse(office.foreground)
                assertTrue(office.tabs.isEmpty())
                assertFalse(office.canUseChromium)
                assertSame(office, spaces.reviewIsolated(id))
                assertSame(draft, root.current)
                root.foreground = false
                assertFalse(spaces.chooseForLink(root, office))
                root.foreground = true
                assertTrue(spaces.chooseForLink(root, office))
                assertTrue(office.foreground && draft.alive)
                assertEquals(2, spaces.states.size)
                assertFalse(spaces.chooseForLink(root, root))
                assertTrue(spaces.chooseForLink(office, root))
                assertSame(draft, root.current)
                spaces.clearIsolated()
                assertFalse(spaces.chooseForLink(root, office))
            } finally {
                spaces.close()
            }
        }
        Unit
    }

    @Test
    fun isolatedDraftSurvivesItsRemoteCloseWhileOrdinaryTabsStayIndependent() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val root = BrowserState(core)
            val spaces = BrowserPartitions(root)
            try {
                root.open("https://lake.test")
                root.drain()
                val draft = requireNotNull(root.current)
                draft.userInput()
                draft.lifecycle(true, true)
                core.perform(Action.GLOBAL_ENGINE, "", "Gecko")
                spaces.open(null, "Office", chromium = true)
                val office = spaces.current
                val partition = requireNotNull(office.partition)
                assertFalse(root.foreground || draft.visible || office.protectedSpace)
                assertEquals("Office", office.side.spaceName)
                assertTrue(office.side.rows.isEmpty())
                assertEquals(Engine.Chromium, office.localEngine("Chromium"))
                val id = partition.id
                office.open("https://notes.test")
                office.drain()
                val edited = requireNotNull(office.current)
                val original = edited.id
                assertEquals(partition.context, edited.privateContext)
                assertNotNull(office.comparison(original))
                edited.userInput()
                office.drain()
                var erasures = 0
                partition.keepGecko { AutoCloseable { erasures++ } }
                spaces.main()
                assertFalse(office.foreground)
                assertSame(draft, root.current)
                assertEquals(1, root.side.rows.size)
                assertTrue(spaces.hasParkedEdits())
                office.core.closeTab(original)
                spaces.trim(0)
                spaces.open(id, "", chromium = true)
                assertSame(office, spaces.current)
                assertTrue(office.side.rows.isEmpty())
                assertSame(edited, office.current)
                assertEquals(office.selected, office.recovered.single())
                assertTrue(edited.alive && edited.recovered)
                spaces.main()
                assertEquals(0, erasures)
                assertTrue(root.recovered.isEmpty())
                spaces.clearIsolated()
                assertEquals(1, erasures)
                assertFalse(edited.alive)
                assertTrue(draft.alive)
                assertSame(root, spaces.states.single())

                spaces.open(id, "", chromium = true)
                val reopened = requireNotNull(spaces.current.partition)
                assertNotEquals(partition.context, reopened.context)
                assertEquals(partition.profile, reopened.profile)
                assertTrue(spaces.current.recovered.isEmpty())
            } finally {
                spaces.close()
            }
        }
        Unit
    }

    @Test
    fun pendingEngineSwitchCannotReplaceAPageAfterSpaceCleanup() = runBlocking {
        for (cleanup in listOf("lock", "erase")) {
            Session.open(folder.newFolder().path, null).use { core ->
                val spaces = BrowserPartitions(BrowserState(core))
                try {
                    spaces.open(null, "Office", chromium = true)
                    val office = spaces.current
                    val spaceId = requireNotNull(office.partition).id
                    office.open("https://office.test/original")
                    office.drain()
                    val id = office.selected
                    val original = requireNotNull(office.current)
                    assertEquals(Engine.Chromium, original.engine)
                    original.driver = ChromiumPage(original)
                    original.committed(original.url, true)
                    original.finished(true)
                    office.requestEngine(id, "Gecko")
                    office.drain()
                    val candidate = requireNotNull(office.replacement)
                    candidate.started()
                    candidate.committed("https://stale.test/", true)
                    candidate.finished(true)
                    assertTrue(candidate.canReplace)

                    if (cleanup == "lock") spaces.lock(office)
                    else {
                        office.clearSites()
                        office.drain()
                    }
                    assertFalse(original.alive)
                    assertFalse(candidate.alive)
                    assertNull(office.replacement)
                    if (cleanup == "lock") spaces.open(spaceId, "", chromium = true)
                    val reopened = spaces.current
                    reopened.select(id)
                    reopened.drain()
                    val current = requireNotNull(reopened.current)
                    assertEquals("office.test", current.host)

                    candidate.committed("https://stale.test/late", true)
                    candidate.finished(true)
                    office.settleSwitch(candidate)
                    if (office === reopened) reopened.drain()
                    assertSame(current, reopened.current)
                    assertTrue(current.alive)
                    assertEquals("office.test", reopened.row?.host)
                    assertNull(reopened.replacement)
                } finally {
                    spaces.close()
                }
            }
        }
        Unit
    }

    @Test
    fun isolatedGeckoContextOutlivesTheLastTabButNotTheSpace() = runBlocking {
        Session.open(folder.newFolder().path, null).use { core ->
            val spaces = BrowserPartitions(BrowserState(core))
            try {
                spaces.open(null, "Travel", chromium = false)
                val travel = spaces.current
                val partition = requireNotNull(travel.sitePartition)
                val live = mutableSetOf<String>()
                var started = 0
                var released = 0
                fun keep(id: String): AutoCloseable {
                    assertTrue(live.add(id))
                    started++
                    return AutoCloseable {
                        assertTrue(live.remove(id))
                        released++
                    }
                }
                repeat(2) {
                    travel.open("https://lake.test/$it")
                    travel.drain()
                    val tab = requireNotNull(travel.current)
                    assertSame(partition, tab.partition)
                    assertEquals(partition.context, tab.privateContext)
                    partition.keepGecko(::keep)
                    travel.closeTab(tab.id)
                    travel.drain()
                    assertTrue(travel.tabs.isEmpty())
                    assertEquals(setOf(partition.context), live)
                }
                assertEquals(1, started)
                spaces.main()
                spaces.trim(0)
                spaces.open(null, "Work", chromium = false)
                val work = requireNotNull(spaces.current.sitePartition)
                work.keepGecko(::keep)
                assertEquals(2, live.size)
                spaces.lock(travel)
                partition.close()
                assertEquals(setOf(work.context), live)
                assertEquals(1, released)
                assertThrows(IllegalStateException::class.java) { partition.keepGecko(::keep) }
                spaces.close()
                assertTrue(live.isEmpty())
                assertEquals(2, released)
            } finally {
                spaces.close()
            }
        }
        Unit
    }

    @Test
    fun androidWithoutNamedWebViewProfilesUsesPrivateGeckoWhileKeepingThePreference() =
        runBlocking {
            Session.open(folder.newFolder().path, null).use { core ->
                val spaces = BrowserPartitions(BrowserState(core))
                try {
                    spaces.open(null, "Safari", chromium = false)
                    val work = spaces.current
                    val context = requireNotNull(work.partition)
                    work.open("https://bird.test")
                    work.drain()
                    work.requestEngine(work.selected, "Chromium")
                    work.drain()
                    assertEquals("Chromium", work.row!!.requested)
                    val first = requireNotNull(work.current)
                    assertEquals(Engine.Gecko, first.engine)
                    assertNull(work.comparison(first.id))
                    assertEquals(context.context, first.privateContext)
                    work.open("https://swifts.test")
                    work.drain()
                    assertEquals(first.privateContext, work.current?.privateContext)
                    work.show(Card.NewIsolated)
                    assertNull(work.sheet)
                    spaces.main()
                    spaces.open(null, "Gallery", chromium = true)
                    val other = requireNotNull(spaces.current.partition)
                    assertNotEquals(context.profile, other.profile)
                    assertNotEquals(context.context, other.context)
                    assertFalse(requireNotNull(other.profile).contains("Gallery"))
                    val view = spaces.current
                    view.open("https://gallery.test")
                    view.drain()
                    view.requestEngine(view.selected, "Chromium")
                    view.drain()
                    assertEquals(Engine.Chromium, view.current?.engine)
                    assertSame(other, view.current?.partition)
                    assertNull(view.current?.privateContext)
                    assertTrue(core.sidebar().rows.isEmpty())
                } finally {
                    spaces.close()
                }
            }
            Unit
        }

    @Test
    fun coldStartAfterQuittingInIsolatedSpaceNeverReopensProtectedOrReloadsDrafts() = runBlocking {
        val dir = folder.newFolder()
        val phrase = "calm water along the northern shore"
        lateinit var ordinaryFirst: String
        lateinit var ordinarySecond: String
        lateinit var officeId: String
        lateinit var officeTab: String
        lateinit var protectedId: String
        lateinit var protectedTab: String

        Session.open(dir.path, null).use { core ->
            val root = BrowserState(core, profiles = false)
            root.wide = true
            val spaces = BrowserPartitions(root)
            try {
                ordinaryFirst = core.openUrl("", "https://ordinary.test/one").id
                ordinarySecond = core.openUrl("", "https://ordinary.test/two").id
                core.splitTabs(ordinaryFirst, ordinarySecond, false)
                root.observe()
                root.select(ordinaryFirst)
                root.drain()
                requireNotNull(root.current).userInput()
                assertEquals(listOf(ordinaryFirst, ordinarySecond), root.panes)

                spaces.open(null, "Office", chromium = false)
                val office = spaces.current
                officeId = requireNotNull(office.partition).id
                office.open("https://office.test/draft")
                office.drain()
                officeTab = office.selected
                requireNotNull(office.current).userInput()

                val secret =
                    BrowserState(
                        core.createNamedProtected(core.beginProtected(), "Vault", phrase),
                        profiles = false,
                    )
                assertTrue(spaces.enterProtected(office, secret))
                protectedId = requireNotNull(secret.sitePartition).id
                secret.open("https://vault.test/draft")
                secret.drain()
                protectedTab = secret.selected
                requireNotNull(secret.current).userInput()
            } finally {
                spaces.close()
            }
        }

        Session.open(dir.path, null).use { reopened ->
            val root = BrowserState(reopened, profiles = false)
            root.wide = true
            val spaces = BrowserPartitions(root)
            try {
                assertSame(root, spaces.current)
                assertEquals(listOf(root), spaces.states)
                assertFalse(spaces.secureWindow())
                assertEquals(listOf(SpaceKind.ORDINARY), spaces.spaces().map { it.kind })
                assertEquals(ordinaryFirst, root.selected)
                assertEquals(listOf(ordinaryFirst, ordinarySecond), root.panes)
                assertTrue(root.tabs.isEmpty())
                assertTrue(root.recovered.isEmpty())

                spaces.open(officeId, "", chromium = false)
                val office = spaces.current
                assertEquals(officeTab, office.selected)
                assertTrue(office.tabs.isEmpty())
                assertTrue(office.recovered.isEmpty())

                assertEquals(protectedId, reopened.protectedSpaces().single().id)
                reopened.openProtected(reopened.beginProtected(), protectedId, phrase).use { child
                    ->
                    val secret = BrowserState(child, profiles = false)
                    try {
                        assertEquals(protectedTab, secret.selected)
                        assertTrue(secret.tabs.isEmpty())
                        assertTrue(secret.recovered.isEmpty())
                    } finally {
                        secret.close()
                        child.lock()
                    }
                }
            } finally {
                spaces.close()
            }
        }
        Unit
    }

    @Test
    fun coldStartAfterRecoveredDraftAndIsolatedSpaceReturnsToStartPage() = runBlocking {
        val dir = folder.newFolder()
        Session.open(dir.path, null).use { core ->
            val root = BrowserState(core, profiles = false)
            val spaces = BrowserPartitions(root)
            try {
                core.openUrl("", "https://ordinary.test/keep")
                val draft = core.openUrl("", "https://ordinary.test/draft")
                root.observe()
                root.select(draft.id)
                root.drain()
                requireNotNull(root.current).userInput()
                core.closeTab(draft.id)
                root.observe()
                assertTrue(root.selected in root.recovered)
                root.drain()

                spaces.open(null, "Field", chromium = false)
                val field = spaces.current
                field.open("https://field.test/notes")
                field.drain()
                assertTrue(field.selected.isNotEmpty())
            } finally {
                spaces.close()
            }
        }

        Session.open(dir.path, null).use { reopened ->
            val root = BrowserState(reopened, profiles = false)
            try {
                assertTrue(root.selected.isEmpty())
                assertTrue(root.tabs.isEmpty())
                assertTrue(root.recovered.isEmpty())
            } finally {
                root.close()
            }
        }
        Unit
    }
}
