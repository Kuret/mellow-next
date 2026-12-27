package app.mellownext.lab

import android.content.Intent
import android.view.WindowManager
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = StorageTestApplication::class, sdk = [35], qualifiers = "w412dp-h880dp-mdpi")
class ProtectedActivityTest {
    @get:Rule val compose = createEmptyComposeRule()
    private val phrase = "the meadows above a still lake"
    private val app
        get() = RuntimeEnvironment.getApplication() as LabApplication

    private fun submit(value: String) {
        compose.onNode(hasSetTextAction()).performTextInput(value)
        compose.onNode(hasSetTextAction()).performImeAction()
    }

    private fun waitFor(label: String) {
        compose.waitUntil(15000) {
            compose.onAllNodesWithText(label).fetchSemanticsNodes().isNotEmpty()
        }
    }

    @Test
    fun creationAndResumeRequireSeparatePasswordChecks() {
        val root = app.profiles.open()
        val screen = Robolectric.buildActivity(ProtectedActivity::class.java).setup()
        try {
            val window = screen.get().window
            assertNotEquals(0, window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE)
            compose.onNodeWithText("New protected Space").assertIsDisplayed()
            compose.onRoot().saveScreen("protected")
            submit("short")
            compose.onNodeWithText("Choose a password of 15 to 256 characters.").assertIsDisplayed()
            submit(phrase)
            submit("a different password")
            assertTrue(root.protectedSpaces().isEmpty())
            compose
                .onNodeWithText("The passwords don’t match. Enter a new password.")
                .assertIsDisplayed()
            submit(phrase)
            submit(phrase)
            waitFor("Search or enter an address")
            compose.onNodeWithContentDescription("Show sidebar").performClick()
            compose.onNodeWithContentDescription("New folder").performClick()
            submit("Private ideas")
            waitFor("Private ideas")
            assertTrue(root.sidebar().rows.isEmpty())
        } finally {
            screen.pause()
            assertTrue(screen.get().isFinishing)
            screen.stop().destroy()
        }
        val id = root.protectedSpaces().single().id
        val open = Intent(app, ProtectedActivity::class.java).putExtra(ProtectedActivity.SPACE, id)
        val again = Robolectric.buildActivity(ProtectedActivity::class.java, open).setup()
        try {
            compose.onNodeWithText("Private ideas").assertDoesNotExist()
            compose.onNodeWithText("Unlock Protected Space 1").assertIsDisplayed()
            submit("not the right password")
            waitFor("Couldn’t unlock this Space. Check the password and try again.")
            submit(phrase)
            waitFor("Search or enter an address")
            compose.onNodeWithContentDescription("Show sidebar").performClick()
            compose.onNodeWithText("Private ideas").assertIsDisplayed()
            assertTrue(root.sidebar().rows.isEmpty())
            again.get().onTopResumedActivityChanged(false)
            assertTrue(again.get().isFinishing)
        } finally {
            again.pause().stop().destroy()
        }
    }

    @Test
    fun noAccessOnColdRestoreOrUnknownId() {
        val cold = Robolectric.buildActivity(ProtectedActivity::class.java).create()
        assertTrue(cold.get().isFinishing)
        cold.destroy()
        app.profiles.open()
        val open =
            Intent(app, ProtectedActivity::class.java)
                .putExtra(ProtectedActivity.SPACE, "not-a-space")
        val missing = Robolectric.buildActivity(ProtectedActivity::class.java, open).create()
        assertTrue(missing.get().isFinishing)
        missing.destroy()
    }
}
