package app.mellownext.lab

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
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

internal fun Session.collection(): BrowserState {
    val home = sidebar().spaceId
    fun page(title: String, url: String): String {
        val link = openUrl(home, "https://$url")
        describe(link.id, link.navigationId, title)
        return link.id
    }
    for ((title, site) in
        listOf(
            "Ardia" to "ardia.dev",
            "Zen Browser" to "zen-browser.app",
            "GitHub" to "github.com",
            "Wikipedia" to "wikipedia.org",
        )) {
        relocate(page(title, site), DropTarget.ESSENTIALS, "")
    }
    val books = perform(Action.NEW_FOLDER, home, "Reading list")
    val rust = page("The Rust Programming Language", "doc.rust-lang.org/book/")
    val mdn = page("MDN Web Docs", "developer.mozilla.org")
    relocate(rust, DropTarget.INSIDE, books)
    relocate(mdn, DropTarget.INSIDE, books)
    perform(Action.TAB_ENGINE, rust, "Chromium")
    splitTabs(rust, mdn, false)
    val inspiration = perform(Action.NEW_FOLDER, home, "Inspiration")
    relocate(page("The Web Almanac", "almanac.httparchive.org"), DropTarget.INSIDE, inspiration)
    relocate(page("Material Design", "m3.material.io"), DropTarget.INSIDE, inspiration)
    page("The Paris Review", "theparisreview.org")
    page("Firefox Source Docs", "firefox-source-docs.mozilla.org")
    createSpace("Travel")
    createSpace("Work")
    return BrowserState(this).apply {
        select(mdn)
        runBlocking { drain() }
    }
}

@RunWith(BrowserTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w412dp-h880dp-mdpi")
class MobileSidebarTest {
    @get:Rule val compose = createEmptyComposeRule()
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun narrowAddressKeepsTheHostSuffixAndPortVisible() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val host = "a-very-long-subdomain.with-many-labels.example.test:8443"
            val page = core.openUrl(core.sidebar().spaceId, "https://$host/path")
            core.describe(page.id, page.navigationId, "Long address")
            val state = BrowserState(core)
            try {
                state.select(page.id)
                runBlocking { state.drain() }
                activity.get().setContent {
                    MellowTheme(state.prefs.appearance) {
                        MobileSidebar(state, Modifier.width(268.dp).fillMaxHeight())
                    }
                }
                val results = mutableListOf<TextLayoutResult>()
                compose
                    .onNodeWithText(host, useUnmergedTree = true)
                    .assertIsDisplayed()
                    .performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(results) }
                val line = results.single()
                assertEquals(1, line.lineCount)
                assertEquals(TextOverflow.StartEllipsis, line.layoutInput.overflow)
                assertTrue(line.isLineEllipsized(0))
                compose.onNodeWithContentDescription("Copy address").assertIsDisplayed()
                val engine = checkNotNull(state.current).engine
                compose
                    .onNodeWithContentDescription("Rendering engine")
                    .assert(
                        SemanticsMatcher.expectValue(
                            SemanticsProperties.StateDescription,
                            engine.name,
                        )
                    )
                    .assertHasClickAction()
                compose.onRoot().saveScreen("narrow-address")
            } finally {
                activity.pause().stop().destroy()
                state.close()
            }
        }
    }

    @Test
    fun actionsAreReachableInFoldedAndDockedWidths() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val state = core.collection()
            try {
                activity.get().setContent {
                    MellowTheme(state.prefs.appearance) {
                        MobileSidebar(
                            state,
                            Modifier.width(if (state.wide) 268.dp else 348.dp).fillMaxHeight(),
                        )
                    }
                }
                compose.onNodeWithText("MDN Web Docs").assertIsDisplayed()
                compose.onRoot().saveScreen("sidebar")
                compose.onNodeWithText("Reading list").performClick()
                compose.onNodeWithText("MDN Web Docs").assertDoesNotExist()
                compose.onNodeWithText("Reading list").performClick()
                compose.onNodeWithText("MDN Web Docs").assertIsDisplayed()
                compose.onNodeWithText("New tab").assertHasClickAction().performClick()
                compose.runOnIdle {
                    assertEquals(Card.New, state.sheet?.card)
                    state.dismiss()
                    state.preferences { it.copy(appearance = "Dusk") }
                    state.wide = true
                }
                compose.onRoot().saveScreen("docked")
                compose
                    .onNodeWithContentDescription("Rendering engine")
                    .assertIsDisplayed()
                    .performClick()
                compose.runOnIdle {
                    assertEquals(Card.TabEngine, state.sheet?.card)
                    state.dismiss()
                }
                compose.onNodeWithContentDescription("Travel").performClick()
                compose.onNodeWithText("No tabs or folders in the list").assertIsDisplayed()
                compose.onNodeWithContentDescription("Ardia").assertIsDisplayed().performClick()
                compose.runOnIdle { assertEquals("ardia.dev", state.row?.host) }
            } finally {
                activity.pause().stop().destroy()
                state.close()
            }
        }
    }
}
