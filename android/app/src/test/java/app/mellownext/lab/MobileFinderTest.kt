package app.mellownext.lab

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.material3.Surface
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import app.mellownext.core.*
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
}
