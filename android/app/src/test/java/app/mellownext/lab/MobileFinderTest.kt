package app.mellownext.lab

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.material3.Surface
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
}
