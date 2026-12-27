package app.mellownext.lab

import androidx.activity.compose.setContent
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = StorageTestApplication::class, sdk = [35], qualifiers = "w412dp-h880dp-mdpi")
class BrowserActivityTest {
    @get:Rule val compose = createEmptyComposeRule()

    @Test
    fun startupUsesSeparateStorage() {
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            val app = screen.get().application as LabApplication
            val core = app.profiles.open()
            assertNotSame(core, app.session())
            val starter = if (core.hasTrial()) "Join test" else "Search or enter an address"
            compose.waitUntil(10000) {
                compose.onAllNodesWithText(starter).fetchSemanticsNodes().isNotEmpty()
            }
            if (core.hasTrial()) {
                compose.onRoot().saveScreen("enroll")
                compose.onNodeWithText("Use only on this device").performClick()
            }
            compose.onNodeWithContentDescription("Show sidebar").assertIsDisplayed()
            compose.onNodeWithContentDescription("Show sidebar").performClick()
            compose.onNodeWithContentDescription("New folder").performClick()
            compose.onNode(hasSetTextAction()).performTextInput("A local folder")
            compose.onNode(hasSetTextAction()).performImeAction()
            compose.waitUntil(5000) { core.sidebar().rows.any { it.title == "A local folder" } }
            screen.pause().stop()
            screen.restart().start().resume().visible()
            compose.onNodeWithText("A local folder").assertIsDisplayed()
            assertTrue(app.session().sidebar().rows.isEmpty())
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun aDocumentProviderReturnsOnlyASnapshotToReview() {
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            val activity = screen.get()
            val core = (activity.application as LabApplication).profiles.open()
            val starter = if (core.hasTrial()) "Join test" else "Search or enter an address"
            compose.waitUntil(10000) {
                compose.onAllNodesWithText(starter).fetchSemanticsNodes().isNotEmpty()
            }
            if (core.hasTrial()) compose.onNodeWithText("Use only on this device").performClick()
            compose.onNodeWithContentDescription("Show sidebar").performClick()
            compose.onNodeWithContentDescription("Mellow Next menu").performClick()
            compose.onNodeWithText("Settings").performClick()
            compose.onNodeWithText("Import from Zen…").performScrollTo().performClick()
            val shadow = org.robolectric.Shadows.shadowOf(activity)
            val intent = shadow.nextStartedActivityForResult.intent
            assertEquals(android.content.Intent.ACTION_OPEN_DOCUMENT, intent.action)
            val uri = android.net.Uri.parse("content://test.mellownext/zen-file")
            org.robolectric.Shadows.shadowOf(activity.contentResolver)
                .registerInputStream(uri, zenSource.byteInputStream())
            compose.runOnIdle {
                shadow.receiveResult(
                    intent,
                    android.app.Activity.RESULT_OK,
                    android.content.Intent().setData(uri),
                )
            }
            compose.waitUntil(10000) {
                compose.onAllNodesWithText("Pinned").fetchSemanticsNodes().isNotEmpty()
            }
            assertTrue(core.sidebar().essentials.isEmpty())
            compose.onNodeWithText("Import").performClick()
            compose.waitUntil(5000) { core.sidebar().essentials.isNotEmpty() }
            assertEquals("https://lake.test/", core.sidebar().essentials.single().url)
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun invitationHasAnExplicitLocalChoice() {
        val screen =
            Robolectric.buildActivity(androidx.activity.ComponentActivity::class.java).setup()
        try {
            var local = false
            screen.get().setContent {
                MellowTheme("Mist") {
                    WelcomeScreen(true, false, false, { fail() }, { local = true }, {})
                }
            }
            compose.onRoot().saveScreen("invite")
            compose.onNodeWithText("Use only on this device").performClick()
            assertTrue(local)
        } finally {
            screen.pause().stop().destroy()
        }
    }
}
