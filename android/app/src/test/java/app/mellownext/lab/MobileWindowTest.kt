package app.mellownext.lab

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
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
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w412dp-h880dp-mdpi")
class MobileWindowTest {
    @get:Rule val compose = createEmptyComposeRule()
    @get:Rule val folder = TemporaryFolder()

    private fun window(
        theme: String = "Mist",
        right: Boolean = false,
        test: BrowserState.() -> Unit,
    ) {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val state = core.collection()
            try {
                state.home()
                state.preferences { it.copy(appearance = theme, rightSide = right) }
                runBlocking { state.drain() }
                val actions = MobileActions(factory = { error("Unexpected load") })
                activity.get().setContent {
                    MellowTheme(state.prefs.appearance) {
                        MobileWindow(state, actions, Modifier.fillMaxSize())
                    }
                }
                state.test()
            } finally {
                activity.pause().stop().destroy()
                state.close()
            }
        }
    }

    @Test
    fun oneHandedSidebarAndFinder() = window {
        compose.onRoot().saveScreen("locked-edge")
        compose.onNodeWithContentDescription("Show sidebar").performTouchInput {
            swipe(center, center + Offset(290f, 0f), 260)
        }
        compose.onNodeWithText("New tab").assertIsDisplayed()
        compose.onRoot().saveScreen("sheet")
        compose.onNodeWithText("New tab").performClick()
        compose.onNode(hasSetTextAction()).performTextInput("rust")
        compose.onNodeWithText("Switch to tab · Personal").assertIsDisplayed()
        compose.onRoot().saveScreen("finder")
        compose.runOnIdle { back() }
        compose.onNodeWithText("MDN Web Docs").performTouchInput { longClick() }
        compose.onNodeWithText("Rendering engine").performClick()
        compose.onRoot().saveScreen("engines")
        compose.onNodeWithText("Chromium").performClick()
        compose.runOnIdle {
            runBlocking { drain() }
            assertEquals("Chromium", side.rows.single { it.title == "MDN Web Docs" }.tabEngine)
            assertTrue(selected.isBlank())
        }
        compose.onNodeWithContentDescription("Mellow Next menu").performClick()
        compose.onNodeWithText("Settings").performClick()
        compose.onRoot().saveScreen("settings")
    }

    @Test
    fun otherEdgeHasTheSameAffordances() =
        window("Graphite", true) {
            compose.onNodeWithContentDescription("Show sidebar").performClick()
            compose.onNodeWithText("New tab").assertIsDisplayed()
            compose.onRoot().saveScreen("right")
            compose.onRoot().performTouchInput { click(Offset(20f, 210f)) }
            compose.onNodeWithText("New tab").assertDoesNotExist()
            compose.onNodeWithContentDescription("Show sidebar").assertIsDisplayed()
        }

    @Config(qualifiers = "w772dp-h740dp-mdpi")
    @Test
    fun unfoldedTabletDocksAutomatically() =
        window("Dusk") {
            compose.onNodeWithContentDescription("Hide sidebar").assertIsDisplayed()
            compose.onRoot().saveScreen("fold")
            compose.onNodeWithText("New tab").performClick()
            compose.onNode(hasSetTextAction()).performTextInput("> ")
            compose.onRoot().saveScreen("fold-commands")
            compose.runOnIdle {
                assertTrue(docked)
                back()
            }
            compose.onNodeWithContentDescription("Hide sidebar").performClick()
            compose.onNodeWithContentDescription("Show sidebar").assertIsDisplayed()
        }

    @Config(qualifiers = "w832dp-h354dp-mdpi")
    @Test
    fun shortLandscapeRetainsTabSpace() =
        window("Rose") {
            compose.onNodeWithContentDescription("New tab").assertIsDisplayed()
            compose.onNodeWithText("Reading list").assertIsDisplayed()
            compose.onRoot().saveScreen("landscape")
        }
}
