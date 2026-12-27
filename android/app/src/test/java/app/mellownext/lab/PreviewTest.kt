package app.mellownext.lab

import android.content.Intent
import android.net.Uri
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import app.mellownext.core.*
import kotlinx.coroutines.runBlocking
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
class PreviewTest {
    @get:Rule val compose = createEmptyComposeRule()

    private fun incomingFromApp(value: String) =
        Intent(Intent.ACTION_VIEW, Uri.parse(value))
            .addCategory(Intent.CATEGORY_BROWSABLE)
            .putExtra("keep", true)
            .putExtra("url", "https://spoof.test")

    @Test
    fun noExtrasOrPrivilegedSchemesInTheHandler() {
        for (invalid in
            listOf(
                "file:///data/local",
                "data:text/html,test",
                "intent://test",
                "javascript:void(0)",
                "https://u:pass@example.com/",
                "a search",
                "example.org",
                "about:blank",
                "content://sample.record",
            )) {
            assertNull(incoming(incomingFromApp(invalid)))
        }
        assertNull(incoming(Intent(Intent.ACTION_VIEW).putExtra("url", "https://test.example")))
        assertNull(incoming(incomingFromApp("https://test.example").setAction(Intent.ACTION_SEND)))
        val request = incomingFromApp("https://docs.test/hello")
        val app = org.robolectric.RuntimeEnvironment.getApplication() as LabApplication
        val activities =
            app.packageManager.queryIntentActivities(request, 0).map { it.activityInfo.name }
        assertTrue(activities.contains(PreviewActivity::class.java.name))
        assertFalse(activities.contains(BrowserActivity::class.java.name))
        val address = checkNotNull(incoming(request))
        val page = PreviewPage(address)
        assertEquals("docs.test", page.start.host)
        assertNull(page.location)
        assertNull(app.offered.link)
        page.close()
        page.close()
        assertFalse(page.previous())
        assertNull(app.offered.link)
    }

    @Test
    fun redirectsAndFormResultsCannotReplaceTheOfferedAddress() {
        val link = checkNotNull(webAddress("https://docs.test/first"))
        val navigation = PreviewNavigation(link)
        navigation.begin()
        navigation.arrive("https://second.test/redirect")
        assertNull(navigation.offer)
        navigation.finish(true)
        assertEquals("second.test", navigation.location?.host)
        assertEquals(link, navigation.offer)
        navigation.begin()
        assertNull(navigation.offer)
        navigation.arrive("https://second.test/form-receipt")
        navigation.finish(false)
        assertNull(navigation.offer)
        navigation.finish(true)
        assertEquals(link, navigation.offer)
        navigation.arrive("about:blank")
        assertNull(navigation.offer)
    }

    @Test
    fun dismissKeepsNoRecordAndTheSecondConfirmationTargetsTheRightSpace() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val app = screen.get().application as LabApplication
        val session = app.profiles.open()
        val space = session.createSpace("Reading")
        val target = session.perform(Action.NEW_FOLDER, space, "Later")
        val state = BrowserState(session)
        val address = checkNotNull(incoming(incomingFromApp("https://docs.test/chapter-1")))
        try {
            screen.get().setContent {
                MellowTheme("Mist") {
                    app.offered.link?.let { KeepDialog(state, it, app.offered::clear) }
                }
            }
            compose.runOnIdle { app.offered.offer(address) }
            compose.onNodeWithText("Reading").performClick()
            compose.onNodeWithText("Later").assertIsDisplayed()
            compose.onNodeWithText("Cancel").performClick()
            compose.waitForIdle()
            assertNull(app.offered.link)
            assertTrue(session.findTabs("", "docs.test", 10u).isEmpty())
            compose.runOnIdle { app.offered.offer(address) }
            compose.onNodeWithText("Reading").performClick()
            compose.onNodeWithText("Later").performClick()
            compose.waitForIdle()
            assertNull(app.offered.link)
            runBlocking { state.drain() }
            assertEquals(target, state.row?.parentId)
            assertEquals("https://docs.test/chapter-1", state.row?.url)
            assertTrue(session.recent().isEmpty())
        } finally {
            state.close()
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun invalidExternalRequestsStopBeforeCreatingAnEngine() {
        val screen =
            Robolectric.buildActivity(
                    PreviewActivity::class.java,
                    incomingFromApp("file:///example"),
                )
                .create()
        try {
            assertTrue(screen.get().isFinishing)
            assertNull(screen.get().intent.data)
        } finally {
            screen.destroy()
        }
    }
}
