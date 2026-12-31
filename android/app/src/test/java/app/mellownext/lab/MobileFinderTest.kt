package app.mellownext.lab

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.material3.Surface
import androidx.compose.runtime.*
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import app.mellownext.core.*
import java.time.ZoneId
import java.time.ZonedDateTime
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(BrowserTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w412dp-h880dp-mdpi")
class MobileFinderTest {
    @get:Rule val compose = createEmptyComposeRule()
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun oneFieldSearchesOnlyLocalTabsUntilSubmitted() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val state = core.collection()
            try {
                val existing = core.revision()
                activity.get().setContent {
                    MellowTheme("Mist") {
                        Surface { MobileFinder(state, Sheet(Card.New, state.selected)) }
                    }
                }
                val field = compose.onNode(hasSetTextAction())
                field.performTextInput("rust")
                compose.onNodeWithText("The Rust Programming Language").assertIsDisplayed()
                compose.runOnIdle { assertEquals(existing, core.revision()) }
                field.performTextReplacement("rust-lang.org")
                field.performImeAction()
                compose.runOnIdle {
                    runBlocking { state.drain() }
                    assertEquals("rust-lang.org", state.row?.host)
                }
                field.performTextReplacement("> appe")
                compose.onNodeWithText("Appearance").performClick()
                compose.runOnIdle { assertEquals(Card.Appearance, state.sheet?.card) }
            } finally {
                activity.pause().stop().destroy()
                state.close()
            }
        }
    }

    @Test
    fun renameKeepsTheOpeningRevisionUntilTheUserReopensTheField() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val profiles = BrowserProfiles(activity.get().applicationContext, testStore())
        profiles.open().use { core ->
            val home = core.sidebar().spaceId
            val tab = core.openUrl(home, "https://rename.test/").id
            val folderId = core.perform(Action.NEW_FOLDER, "", "Folder")
            val state = BrowserState(core, profiles = false)
            state.profileEdits = profiles.edits
            try {
                activity.get().setContent {
                    MellowTheme("Mist") {
                        Surface { state.sheet?.let { MobileFinder(state, it) } }
                    }
                }
                val field = compose.onNode(hasSetTextAction())
                fun checkRename(card: Card, id: String) {
                    fun change(name: String) {
                        if (card == Card.RenameSpace) core.renameSpace(id, name)
                        else core.perform(Action.RENAME, id, name)
                    }
                    fun name() =
                        if (card == Card.RenameSpace) core.sidebar().spaceName
                        else core.sidebar().item(id)?.title

                    compose.runOnIdle {
                        change("Original")
                        state.show(card, id)
                    }
                    field.assertIsFocused().assertTextContains("Original")
                    field.performTextReplacement("Draft")
                    compose.runOnIdle {
                        change("Peer")
                        state.observe()
                    }
                    field.assertIsFocused().assertTextContains("Draft")
                    field.performImeAction()
                    compose.runOnIdle {
                        runBlocking { state.drain() }
                        assertNull(state.sheet)
                        assertEquals("Peer", name())
                        assertNotNull(state.message)
                        state.message = null
                        state.show(card, id)
                    }
                    field.assertIsFocused().assertTextContains("Peer")
                    field.performTextReplacement("Retry")
                    field.performImeAction()
                    compose.runOnIdle {
                        runBlocking { state.drain() }
                        assertEquals("Retry", name())
                        assertNull(state.message)
                    }
                }
                checkRename(Card.Rename, tab)
                checkRename(Card.Rename, folderId)
                checkRename(Card.RenameSpace, home)
            } finally {
                activity.pause().stop().destroy()
                state.close()
            }
        }
    }

    @Test
    fun highlightFollowsTabAcrossReorder() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val home = core.sidebar().spaceId
            fun page(title: String, url: String): String {
                val visit = core.openUrl(home, url)
                core.describe(visit.id, visit.navigationId, title)
                return visit.id
            }
            val start = page("Home", "https://home.test/")
            val alpha = page("Docs Alpha", "https://alpha.test/")
            val beta = page("Docs Beta", "https://beta.test/")
            page("Docs Gamma", "https://gamma.test/")
            val state =
                BrowserState(core).apply {
                    select(start)
                    runBlocking { drain() }
                }
            try {
                activity.get().setContent {
                    MellowTheme("Mist") {
                        Surface { MobileFinder(state, Sheet(Card.New, state.selected)) }
                    }
                }
                val field = compose.onNode(hasSetTextAction())
                field.performTextInput("docs")
                compose.onNodeWithText("Docs Beta").assertIsDisplayed()
                field.performKeyInput { pressKey(Key.DirectionDown) }
                field.performKeyInput { pressKey(Key.DirectionDown) }
                compose.runOnIdle {
                    core.perform(Action.RENAME, alpha, "Docs Zebra")
                    state.observe()
                }
                compose.onNodeWithText("Docs Zebra").assertIsDisplayed()
                field.performKeyInput { pressKey(Key.Enter) }
                compose.runOnIdle {
                    runBlocking { state.drain() }
                    assertEquals(beta, state.selected)
                }
            } finally {
                activity.pause().stop().destroy()
                state.close()
            }
        }
    }

    @Test
    fun removedHighlightBlocksEnterUntilKeyboardRecovery() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val home = core.sidebar().spaceId
            fun page(title: String, url: String): String {
                val visit = core.openUrl(home, url)
                core.describe(visit.id, visit.navigationId, title)
                return visit.id
            }
            val start = page("Home", "https://home.test/")
            val alpha = page("Docs Alpha", "https://alpha.test/")
            val beta = page("Docs Beta", "https://beta.test/")
            val state =
                BrowserState(core).apply {
                    select(start)
                    runBlocking { drain() }
                }
            try {
                activity.get().setContent {
                    MellowTheme("Mist") {
                        Surface { MobileFinder(state, Sheet(Card.New, state.selected)) }
                    }
                }
                val field = compose.onNode(hasSetTextAction())
                field.performTextInput("docs")
                compose.onNodeWithText("Docs Beta").assertIsDisplayed()
                field.performKeyInput { pressKey(Key.DirectionDown) }
                field.performKeyInput { pressKey(Key.DirectionDown) }
                var revision = core.revision()
                compose.runOnIdle {
                    core.closeTab(beta)
                    state.observe()
                    revision = core.revision()
                }
                compose.onNodeWithText("Docs Beta").assertDoesNotExist()
                field.performKeyInput { pressKey(Key.Enter) }
                field.performImeAction()
                compose.runOnIdle {
                    runBlocking { state.drain() }
                    assertEquals(start, state.selected)
                    assertEquals(revision, core.revision())
                }
                field.performKeyInput { pressKey(Key.DirectionDown) }
                field.performKeyInput { pressKey(Key.DirectionDown) }
                field.performKeyInput { pressKey(Key.Enter) }
                compose.runOnIdle {
                    runBlocking { state.drain() }
                    assertEquals(alpha, state.selected)
                }
            } finally {
                activity.pause().stop().destroy()
                state.close()
            }
        }
    }

    @Test
    fun positionSheetFollowsTargetAcrossReorder() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val home = core.sidebar().spaceId
            fun page(title: String, url: String): String {
                val visit = core.openUrl(home, url)
                core.describe(visit.id, visit.navigationId, title)
                return visit.id
            }
            val source = page("Move Me", "https://source.test/")
            val alpha = page("Docs Alpha", "https://alpha.test/")
            val beta = page("Docs Beta", "https://beta.test/")
            val gamma = page("Docs Gamma", "https://gamma.test/")
            val state =
                BrowserState(core).apply {
                    select(source)
                    runBlocking { drain() }
                }
            try {
                activity.get().setContent {
                    MellowTheme("Mist") {
                        Surface { MobileFinder(state, Sheet(Card.Position, source)) }
                    }
                }
                val field = compose.onNode(hasSetTextAction())
                field.performTextInput("docs")
                compose.onNodeWithText("Docs Beta").assertIsDisplayed()
                field.performKeyInput { pressKey(Key.DirectionDown) }
                compose.runOnIdle {
                    core.relocate(gamma, DropTarget.BEFORE, alpha)
                    core.perform(Action.RENAME, beta, "Docs Beta updated")
                    state.observe()
                }
                field.performKeyInput { pressKey(Key.Enter) }
                compose.runOnIdle {
                    runBlocking { state.drain() }
                    assertEquals(listOf(gamma, alpha, source, beta), state.side.rows.map { it.id })
                }
            } finally {
                activity.pause().stop().destroy()
                state.close()
            }
        }
    }

    private fun movedFromWork(remove: Boolean, check: (BrowserState, String, String) -> Unit) {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val home = core.sidebar().spaceId
            val work = core.createSpace("Work")
            val moved = core.openUrl(work, "https://report.test/").id
            val state =
                BrowserState(core).apply {
                    changeSpace(work)
                    select(moved)
                    runBlocking { drain() }
                    show(Card.New)
                }
            try {
                activity.get().setContent {
                    MellowTheme("Mist") {
                        Surface { state.sheet?.let { MobileFinder(state, it) } }
                    }
                }
                val field = compose.onNode(hasSetTextAction())
                field.performTextInput("fresh.test")
                compose.runOnIdle {
                    core.relocate(moved, DropTarget.SPACE, home)
                    if (remove) core.removeSpace(work)
                    state.observe()
                    assertEquals(home, state.side.spaceId)
                }
                field.assertTextContains("fresh.test")
                field.performImeAction()
                compose.runOnIdle { runBlocking { state.drain() } }
                check(state, work, moved)
            } finally {
                activity.pause().stop().destroy()
                state.close()
            }
        }
    }

    @Test
    fun typedAddressStaysInTheOriginalSpaceAfterAPeerMove() =
        movedFromWork(remove = false) { state, work, moved ->
            compose.runOnIdle {
                assertNull(state.sheet)
                assertEquals(work, state.side.spaceId)
                assertEquals("fresh.test", state.row?.host)
                assertFalse(state.side.rows.any { it.id == moved })
            }
        }

    @Test
    fun typedAddressStaysInTheFieldWhenTheOriginalSpaceIsRemoved() =
        movedFromWork(remove = true) { state, _, moved ->
            compose.onNode(hasSetTextAction()).assertTextContains("fresh.test")
            compose.runOnIdle {
                assertEquals("This Space is no longer available.", state.message)
                assertEquals(listOf(moved), state.side.rows.map { it.id })
                assertEquals(moved, state.selected)
            }
        }

    @Test
    fun formatVisitTimeHandlesZeroTodayYesterdaySameYearAndPriorYear() {
        val zone = ZoneId.of("UTC")
        val now = ZonedDateTime.of(2026, 12, 31, 15, 30, 0, 0, zone)
        assertEquals("", formatVisitTime(0L, now))
        assertEquals("", formatVisitTime(-5L, now))
        val today = ZonedDateTime.of(2026, 12, 31, 10, 5, 0, 0, zone)
        assertEquals("Today, 10:05", formatVisitTime(today.toInstant().toEpochMilli(), now))
        val yesterday = ZonedDateTime.of(2026, 12, 30, 21, 45, 0, 0, zone)
        assertEquals(
            "Yesterday, 21:45",
            formatVisitTime(yesterday.toInstant().toEpochMilli(), now),
        )
        val earlier = ZonedDateTime.of(2026, 3, 4, 8, 15, 0, 0, zone)
        assertEquals(
            earlier.format(DateTimeFormatter.ofPattern("d MMM, HH:mm")),
            formatVisitTime(earlier.toInstant().toEpochMilli(), now),
        )
        val prior = ZonedDateTime.of(2025, 11, 2, 19, 0, 0, 0, zone)
        assertEquals(
            prior.format(DateTimeFormatter.ofPattern("d MMM yyyy, HH:mm")),
            formatVisitTime(prior.toInstant().toEpochMilli(), now),
        )
    }

    @Test
    fun finderSuggestionsUseFullHistoryAfterTabsAndPreserveLimits() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val home = core.sidebar().spaceId
            val openTab = core.openUrl(home, "https://guide.example/open")
            core.describe(openTab.id, openTab.navigationId, "Open Guide")
            core.rememberVisit(openTab.id, openTab.navigationId)
            var cursor = core.openUrl(home, "https://guide.example/0")
            for (i in 1..15) {
                cursor =
                    core.navigate(cursor.id, cursor.navigationId, "https://guide.example/item-$i")
                val title = if (i == 1) "Rust Field Guide" else "Guide Entry $i"
                core.describe(cursor.id, cursor.navigationId, title)
                core.rememberVisit(cursor.id, cursor.navigationId)
            }
            core.closeTab(cursor.id)
            val state = BrowserState(core)
            try {
                val combined =
                    state.suggestions(
                        Sheet(Card.New, state.selected),
                        "guide",
                        core.historySuggestions("guide", 20u),
                    )
                assertEquals(12, combined.size)
                assertEquals("tab:${openTab.id}", combined[1].key)
                assertFalse(combined.any { it.key == "recent:${openTab.url}" })

                activity.get().setContent {
                    MellowTheme("Mist") {
                        Surface { MobileFinder(state, Sheet(Card.New, state.selected)) }
                    }
                }
                val field = compose.onNode(hasSetTextAction())
                field.performTextInput("rust item-1")
                compose.waitUntil(5000) {
                    compose
                        .onAllNodesWithText("Rust Field Guide")
                        .fetchSemanticsNodes()
                        .isNotEmpty()
                }
                compose.onNodeWithText("Rust Field Guide").assertIsDisplayed()
            } finally {
                activity.pause().stop().destroy()
                state.close()
            }
        }
    }

    @Test
    fun historyShowsRepeatsPaginationSearchAndClearsOnLock() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val home = core.sidebar().spaceId
            var visit = core.openUrl(home, "https://archive.test/origin")
            core.describe(visit.id, visit.navigationId, "Archive Origin")
            core.rememberVisit(visit.id, visit.navigationId)
            for (i in 2..49) {
                visit = core.navigate(visit.id, visit.navigationId, "https://archive.test/$i")
                core.describe(visit.id, visit.navigationId, "Archive $i")
                core.rememberVisit(visit.id, visit.navigationId)
            }
            visit = core.navigate(visit.id, visit.navigationId, "https://repeat.test/notes")
            core.describe(visit.id, visit.navigationId, "Repeat Notes")
            core.rememberVisit(visit.id, visit.navigationId)
            visit = core.navigate(visit.id, visit.navigationId, "https://archive.test/50")
            core.describe(visit.id, visit.navigationId, "Archive 50")
            core.rememberVisit(visit.id, visit.navigationId)
            visit = core.navigate(visit.id, visit.navigationId, "https://repeat.test/notes")
            core.describe(visit.id, visit.navigationId, "Repeat Notes")
            core.rememberVisit(visit.id, visit.navigationId)

            val state = BrowserState(core)
            try {
                activity.get().setContent {
                    MellowTheme("Mist") {
                        Surface { MobileFinder(state, Sheet(Card.History)) }
                    }
                }
                compose.waitUntil(5000) {
                    compose.onAllNodesWithText("Repeat Notes").fetchSemanticsNodes().size == 2
                }
                val field = compose.onNode(hasSetTextAction())
                field.performTextInput("archive origin")
                compose.waitUntil(5000) {
                    compose.onAllNodesWithText("Archive Origin").fetchSemanticsNodes().isNotEmpty()
                }
                compose.onNodeWithText("Repeat Notes").assertDoesNotExist()
                field.performTextReplacement("")
                compose.waitUntil(5000) {
                    compose.onAllNodesWithText("Repeat Notes").fetchSemanticsNodes().size == 2
                }
                compose.onNode(hasScrollToIndexAction()).performScrollToIndex(50)
                compose.onNodeWithText("Older visits").assertIsDisplayed().performClick()
                compose.waitUntil(5000) {
                    compose.onAllNodesWithText("Older visits").fetchSemanticsNodes().isEmpty() &&
                        compose
                            .onAllNodesWithText("Loading older visits…")
                            .fetchSemanticsNodes()
                            .isEmpty()
                }
                compose.onNode(hasScrollToIndexAction()).performScrollToIndex(51)
                compose.onNodeWithText("Archive Origin").assertIsDisplayed()

                compose.runOnIdle {
                    core.lock()
                    state.observe()
                }
                compose.onNodeWithText("Archive Origin").assertDoesNotExist()
                compose.onNodeWithText("Repeat Notes").assertDoesNotExist()

                compose.runOnIdle {
                    core.unlock()
                    state.observe()
                }
                compose.waitUntil(5000) {
                    compose.onAllNodesWithText("Repeat Notes").fetchSemanticsNodes().size == 2
                }
                compose.onAllNodesWithText("Repeat Notes").onFirst().performClick()
                compose.runOnIdle {
                    runBlocking { state.drain() }
                    assertEquals("https://repeat.test/notes", state.row?.url)
                }
            } finally {
                activity.pause().stop().destroy()
                state.close()
            }
        }
    }

    @Test
    fun historyRefreshesOnRevisionChangeAndCopyMatchesSessionScope() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            Session.open(folder.newFolder().path, null).use { core ->
                val home = core.sidebar().spaceId
                val page = core.openUrl(home, "https://journal.test/entry")
                core.describe(page.id, page.navigationId, "Journal Entry")
                core.rememberVisit(page.id, page.navigationId)
                val closed = core.openUrl(home, "https://closed.test/one")
                core.closeTab(closed.id)

                val ordinary = BrowserState(core)
                try {
                    activity.get().setContent {
                        MellowTheme("Mist") {
                            Surface { MobileFinder(ordinary, Sheet(Card.History)) }
                        }
                    }
                    compose.waitUntil(5000) {
                        compose
                            .onAllNodesWithText("Journal Entry")
                            .fetchSemanticsNodes()
                            .isNotEmpty() &&
                            compose.onAllNodesWithText("Closed").fetchSemanticsNodes().isNotEmpty()
                    }
                    compose.runOnIdle {
                        core.clearHistory()
                        ordinary.observe()
                    }
                    compose.waitUntil(5000) {
                        compose
                            .onAllNodesWithText("Journal Entry")
                            .fetchSemanticsNodes()
                            .isEmpty() &&
                            compose
                                .onAllNodesWithText("No visits")
                                .fetchSemanticsNodes()
                                .isNotEmpty()
                    }
                    compose.onNodeWithText("Closed").assertDoesNotExist()
                } finally {
                    ordinary.close()
                }

                core.createIsolated("Studio").use { isolatedCore ->
                    val isolated = BrowserState(isolatedCore)
                    try {
                        var menu by mutableStateOf(Card.Clear)
                        activity.get().setContent {
                            MellowTheme("Mist") {
                                Surface { MobileMenu(isolated, Sheet(menu), MobileActions()) }
                            }
                        }
                        compose
                            .onNodeWithText("in this Space on this device", substring = true)
                            .assertIsDisplayed()

                        compose.runOnIdle { menu = Card.Sync }
                        compose
                            .onNodeWithText("Tabs, visits and sign-ins stay on this device.")
                            .performScrollTo()
                            .assertIsDisplayed()

                        compose.runOnIdle { menu = Card.Settings }
                        compose
                            .onNodeWithText("Visits in this Space stay on this device.")
                            .performScrollTo()
                            .assertIsDisplayed()
                    } finally {
                        isolated.close()
                    }
                }
            }
        } finally {
            activity.pause().stop().destroy()
        }
    }
}
