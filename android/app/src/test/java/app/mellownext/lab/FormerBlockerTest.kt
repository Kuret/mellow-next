package app.mellownext.lab

import android.os.Looper
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import java.io.File
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(BrowserTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = StorageTestApplication::class, sdk = [35], qualifiers = FOLDED)
class FormerBlockerTest {
    @get:Rule val compose = createEmptyComposeRule()
    private val app
        get() = RuntimeEnvironment.getApplication() as StorageTestApplication

    private fun waitFor(condition: () -> Boolean) =
        compose.waitUntil(7500) {
            shadowOf(Looper.getMainLooper()).idle()
            condition()
        }

    private fun sees(text: String) =
        compose.onAllNodesWithText(text).fetchSemanticsNodes(false).isNotEmpty()

    private fun oldInstall() =
        File(app.filesDir, "mozilla/ab12.default/extensions/uBlock0@raymondhill.net.xpi").apply {
            parentFile!!.mkdirs()
            writeText("xpi")
        }

    @Test
    fun onlyAProfileWithTheAddOnGetsTheNote() {
        assertFalse(FormerBlocker(app).pending)
        oldInstall()
        val note = FormerBlocker(app)
        assertTrue(note.pending)
        note.accept()
        assertFalse(note.pending)
        assertFalse(FormerBlocker(app).pending)
    }

    @Test
    fun readingTheNoteStartsNoEngineAndSavesNoBlockerSetting() {
        oldInstall()
        app.rules.cookies = true
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            screen.windowFocusChanged(true)
            val owner = screen.get().owner
            waitFor { owner.partitions != null && !owner.busy }
            waitFor { sees("Your uBlock Origin rules are not carried over") }
            compose.runOnIdle { owner.welcome = false }
            repeat(20) { shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(50)) }
            compose.waitForIdle()
            assertFalse(app.geckoStarted)
            assertTrue(runCatching { app.blocker }.isFailure)
            assertFalse(sees("Hide cookie notices?"))
            assertEquals(emptyList<String>(), app.rules.calls)
            // Nothing that an earlier version would refuse is in the profile.
            val core = app.profiles.open()
            assertEquals(0uL, core.sidebar().pending)
            val settings = core.filterSettings("")
            assertTrue(settings.enabled && settings.sites.isEmpty() && settings.rules.isEmpty())

            compose.onNodeWithText("Continue").performClick()
            waitFor { sees("Not now") }
            assertEquals(emptyList<String>(), app.rules.calls)
            compose.onNodeWithText("Not now").performClick()
            waitFor { app.rules.calls.isNotEmpty() }
            assertEquals(listOf("cookies false"), app.rules.calls)
        } finally {
            screen.pause().stop().destroy()
        }
    }
}
