package app.mellownext.lab

import android.view.KeyEvent
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import app.mellownext.core.*
import kotlinx.coroutines.*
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
@Config(application = StorageTestApplication::class, sdk = [35], qualifiers = "w412dp-h880dp-mdpi")
class ComparisonScreenTest {
    @get:Rule val folder = TemporaryFolder()
    @get:Rule val compose = createEmptyComposeRule()

    @Test fun phone() = show("compare")

    @Test @Config(qualifiers = "w876dp-h640dp-mdpi") fun unfolded() = show("compare-fold")

    private fun show(screen: String) {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val mounts = mutableMapOf<MobileTab, TestComparisonEngine>()
        val erased = mutableListOf<MobileSites>()
        val stores =
            ComparisonStores(folder.newFolder(), CoroutineScope(Dispatchers.Unconfined)) {
                erased.add(it)
                true
            }
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.openUrl("", "https://lake.example/compare")
            val state = BrowserState(core, profiles = true)
            try {
                state.select(start.id)
                runBlocking { state.drain() }
                val original = state.current!!
                val actions =
                    MobileActions(
                        comparisonStores = { stores },
                        factory = { page ->
                            page.started()
                            page.committed(page.url, true)
                            page.finished(true)
                            page.comparison?.connect(page) {}
                            TestComparisonEngine().also { mounts[page] = it }
                        },
                    )
                activity.get().setContent {
                    MellowTheme("Dusk") { MobileWindow(state, actions, Modifier.fillMaxSize()) }
                }
                compose.runOnIdle { state.show(Card.TabEngine) }
                compose
                    .onNodeWithText("Compare with linked input…")
                    .performScrollTo()
                    .performClick()
                compose.onNodeWithText("twice", substring = true).assertIsDisplayed()
                compose.onNodeWithText("Lead with Gecko").performClick()
                compose.runOnIdle { runBlocking { state.drain() } }
                compose.onNodeWithText("Linked input").assertIsDisplayed()
                val pair = state.comparing!!
                assertEquals(1, pair.leader)
                assertFalse(original.visible)
                assertEquals(3, mounts.size)
                assertTrue(pair.pages.all { it.sites?.testing == true && it.muted })
                assertSame(original, state.current)
                compose.onRoot().saveScreen(screen)
                compose.onNodeWithText("Chromium").performClick()
                compose.runOnIdle {
                    assertEquals(0, pair.leader)
                    fun change(code: Int) =
                        state.shortcut(
                            KeyEvent(3L, 4L, KeyEvent.ACTION_DOWN, code, 0, KeyEvent.META_CTRL_ON)
                        )
                    assertTrue(change(KeyEvent.KEYCODE_2))
                    assertEquals(1, pair.leader)
                    assertTrue(change(KeyEvent.KEYCODE_1))
                    assertEquals(0, pair.leader)
                }
                compose.runOnIdle { pair.interrupt(1, ComparisonPause.CONTROL) }
                compose.onNodeWithText("Input paused").assertIsDisplayed()
                compose.onNodeWithText("Gecko").assertIsNotEnabled()
                fun option(label: String, status: String) {
                    if (compose.onAllNodesWithText(label).fetchSemanticsNodes().isEmpty())
                        compose.onNodeWithText(status).performClick()
                    compose.onNodeWithText(label).assertIsDisplayed().performClick()
                }
                option("Use separately", "Input paused")
                compose.onNodeWithText("Independent").assertIsDisplayed()
                compose.onNodeWithText("Gecko").assertIsNotEnabled()
                compose.runOnIdle { pair.pages[1].userInput() }
                option("Link", "Independent")
                compose.onNodeWithContentDescription("Close comparison").performClick()
                compose.onNodeWithText("Cancel").performClick()
                compose.runOnIdle { assertSame(pair, state.comparing) }
                compose.onNodeWithContentDescription("Restart both").performClick()
                compose.onNodeWithText("Restart").performClick()
                compose.runOnIdle { runBlocking { state.drain() } }
                compose.onNodeWithText("Linked input").assertIsDisplayed()
                val fresh = state.comparing!!
                assertNotSame(pair, fresh)
                assertEquals(0, fresh.leader)
                assertEquals(1, erased.size)
                assertTrue(fresh.pages.all { it.sites !== erased.first() && it.url == start.url })
                compose.runOnIdle { fresh.pages[0].userInput() }
                compose.onNodeWithContentDescription("Close comparison").performClick()
                compose.onNodeWithText("Discard").performClick()
                compose.runOnIdle {
                    assertNull(state.comparing)
                    assertTrue(pair.pages.all { !it.alive && mounts.getValue(it).closed })
                    assertEquals(2, erased.size)
                    assertSame(original, state.current)
                    assertFalse(mounts.getValue(original).closed)
                    assertTrue(original.visible)
                    assertEquals(start, core.currentVisit(start.id))
                    assertEquals(1, core.sidebar().rows.size)
                }
            } finally {
                activity.pause().stop().destroy()
                state.close()
            }
        }
    }
}
