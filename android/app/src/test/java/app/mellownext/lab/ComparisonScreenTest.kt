package app.mellownext.lab

import android.view.KeyEvent
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import app.mellownext.core.*
import java.time.Duration
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowSystemClock

@RunWith(BrowserTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = StorageTestApplication::class, sdk = [35], qualifiers = "w412dp-h880dp-mdpi")
class ComparisonScreenTest {
    @get:Rule val folder = TemporaryFolder()
    @get:Rule val compose = createEmptyComposeRule()

    @Test fun phone() = show("compare")

    @Test @Config(qualifiers = "w876dp-h640dp-mdpi") fun unfolded() = show("compare-fold")

    @Test @Config(qualifiers = "w320dp-h720dp-mdpi") fun narrow() = show("compare-narrow")

    private fun show(screen: String) {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val mounts = mutableMapOf<MobileTab, TestComparisonEngine>()
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.openUrl("", "https://lake.example/compare")
            val state = BrowserState(core, profiles = true)
            var mismatch = false
            var secret = false
            try {
                state.select(start.id)
                runBlocking { state.drain() }
                val original = state.current!!
                val actions =
                    MobileActions(
                        canLinkInput = { true },
                        factory = { page ->
                            page.started()
                            page.committed(page.url, true)
                            page.finished(true)
                            page.comparison?.let { channel ->
                                channel.connect(page) { raw ->
                                    val query = JSONObject(raw)
                                    if (query.optString("purpose") == "Viewport") {
                                        val id = query.getString("id")
                                        val width = if (page.engine == Engine.Chromium) 390 else 980
                                        channel.receive(
                                            page,
                                            """{"id":"$id","viewport":{"width":$width,"height":436}}""",
                                        )
                                    } else {
                                        val id = query.getLong("id")
                                        val miss = mismatch && page.engine == Engine.Gecko
                                        val result =
                                            if (miss) failed("Control")
                                            else
                                                hit(
                                                    query.getString("at"),
                                                    page = page.engine.ordinal,
                                                    flags = if (secret) 2 else 272,
                                                )
                                        channel.receive(page, """{"id":$id,"result":$result}""")
                                    }
                                }
                            }
                            TestComparisonEngine(page.engine == Engine.Gecko).also {
                                mounts[page] = it
                            }
                        },
                    )
                activity.get().setContent {
                    MellowTheme("Dusk") { MobileWindow(state, actions, Modifier.fillMaxSize()) }
                }
                fun openComparison(): MobileComparison {
                    compose.runOnIdle { state.show(Card.TabEngine) }
                    compose
                        .onNodeWithText("Compare with linked input…")
                        .performScrollTo()
                        .performClick()
                    compose.onNodeWithText("signed in to in that engine", substring = true).assertIsDisplayed()
                    compose.onNodeWithText("Lead with Gecko").performClick()
                    compose.runOnIdle { runBlocking { state.drain() } }
                    compose.onNodeWithText("Following").assertIsDisplayed()
                    return state.comparing!!
                }
                val pair = openComparison()
                assertEquals(1, pair.leader)
                assertFalse(original.visible)
                assertEquals(3, mounts.size)
                assertTrue(pair.pages.all { it.sites === original.sites && it.muted })
                assertSame(original, state.current)
                compose.mainClock.advanceTimeBy(400)
                compose
                    .onNode(hasText("Chromium") and hasText("Viewport 390 by 436 CSS pixels"))
                    .assertIsDisplayed()
                compose
                    .onNode(hasText("Gecko") and hasText("Viewport 980 by 436 CSS pixels"))
                    .assertIsDisplayed()
                compose.onRoot().saveScreen(screen)
                activity.windowFocusChanged(true)
                rest(pair)
                fun option(label: String, status: String) {
                    if (compose.onAllNodesWithText(label).fetchSemanticsNodes().isEmpty())
                        compose.onNodeWithText(status).performClick()
                    compose.onNodeWithText(label).assertIsDisplayed().performClick()
                }
                val mirror = "Mirror clicks and typing"
                option(mirror, "Following")
                compose.onNodeWithText("there is no guarantee", substring = true).assertIsDisplayed()
                compose.onNode(isDialog()).saveScreen("$screen-mirror")
                compose.onNodeWithText("Cancel").performClick()
                compose.onNodeWithText("Following").assertIsDisplayed()
                option(mirror, "Following")
                compose.onNode(hasText(mirror) and hasAnyAncestor(isDialog())).performClick()
                compose.onNodeWithText("Mirroring").assertIsDisplayed()
                compose.onAllNodesWithText("Mirror").assertCountEquals(2)
                compose.onRoot().saveScreen("$screen-mirroring")
                rest(pair)
                val sample = "Insert “Café 42”"
                if (compose.onAllNodesWithText(sample).fetchSemanticsNodes().isEmpty())
                    compose.onNodeWithText("Mirroring").performClick()
                compose.onNodeWithText(sample).assertIsEnabled().performClick()
                compose
                    .onNodeWithText("Tap an empty text field in the Gecko pane.")
                    .assertIsDisplayed()
                compose.onRoot().saveScreen("$screen-sample")
                compose.onNodeWithText("Cancel").performClick()
                compose.runOnIdle {
                    assertNull(pair.fieldChoice)
                    assertTrue(mounts.values.all { it.touches.isEmpty() })
                }
                fun sizes() = pair.pages.map { mounts.getValue(it).viewport }
                val views = compose.runOnIdle { sizes() }
                assertTrue(views.all { it.first > 0 && it.second > 0 })
                compose.runOnIdle {
                    secret = true
                    pair.gesture(1, ComparisonAction.PRESS)
                    secret = false
                    assertEquals(ComparisonPause.SENSITIVE, pair.reason)
                }
                compose
                    .onNodeWithText("could sign you in", substring = true)
                    .assertIsDisplayed()
                compose.onRoot().saveScreen("$screen-sensitive")
                compose.runOnIdle {
                    assertEquals(views, sizes())
                    pair.link(1)
                }
                // Each pane walks its own history. Back never reaches the other engine.
                val (chromium, gecko) = pair.pages.map { mounts.getValue(it) }
                fun systemBack() = compose.runOnIdle {
                    activity.get().onBackPressedDispatcher.onBackPressed()
                }
                compose.onNodeWithContentDescription("Back in Gecko").assertDoesNotExist()
                compose.runOnIdle { pair.pages.forEach { it.back = true } }
                val target =
                    compose
                        .onNodeWithContentDescription("Back in Chromium")
                        .assertIsDisplayed()
                        .fetchSemanticsNode()
                        .touchBoundsInRoot
                assertTrue(minOf(target.width, target.height) >= 48f)
                compose.onRoot().saveScreen("$screen-history-linked")
                systemBack()
                compose.onNodeWithText("Mirroring").assertIsDisplayed()
                compose.runOnIdle {
                    assertSame(pair, state.comparing)
                    assertEquals(listOf(false), gecko.travels)
                    assertEquals(listOf(false), chromium.travels)
                    pair.useSeparately()
                    chromium.travels.clear()
                    pair.pages[1].back = false
                    pair.pages[1].forward = true
                }
                systemBack()
                compose
                    .onNodeWithText("Gecko can’t go back.", substring = true)
                    .assertIsDisplayed()
                compose.onRoot().saveScreen("$screen-history")
                if (screen == "compare-fold") {
                    compose
                        .onNodeWithText("Gecko can’t go back.", substring = true)
                        .performTouchInput { click() }
                    compose.runOnIdle {
                        assertNull(pair.historyNote)
                        assertTrue(chromium.touches.isEmpty() && gecko.touches.isEmpty())
                    }
                } else compose.mainClock.advanceTimeBy(4200)
                compose.onNodeWithText("can’t go back", substring = true).assertDoesNotExist()
                val header = compose.onNodeWithText("Chromium").fetchSemanticsNode().boundsInRoot
                compose.onRoot().performTouchInput {
                    click(Offset(header.center.x, header.bottom + 90f))
                }
                systemBack()
                compose.onNodeWithContentDescription("Forward in Gecko").performClick()
                compose.runOnIdle {
                    assertEquals(listOf(false), chromium.travels)
                    assertEquals(listOf(false, true), gecko.travels)
                    assertTrue(gecko.touches.isEmpty())
                    chromium.touches.clear()
                    pair.pages.forEach {
                        it.back = false
                        it.forward = false
                    }
                    pair.link(1)
                }
                compose.onNodeWithText("Following").assertIsDisplayed()
                rest(pair)
                compose
                    .onNodeWithContentDescription("Compare pixels")
                    .assertIsEnabled()
                    .performClick()
                compose.waitUntil(4000) {
                    compose
                        .onAllNodesWithText("pixels differ", substring = true)
                        .fetchSemanticsNodes()
                        .isNotEmpty()
                }
                compose.onNodeWithContentDescription("Differences in orange").assertIsDisplayed()
                compose.onNode(isDialog()).saveScreen("$screen-pixels")
                compose.onNodeWithText("3,000 of", substring = true).assertIsDisplayed()
                compose.onNodeWithText("Include small changes").performClick()
                compose.waitUntil(4000) {
                    compose
                        .onAllNodesWithText("pixels differ", substring = true)
                        .fetchSemanticsNodes()
                        .isNotEmpty()
                }
                compose.onNodeWithText("3,000 of", substring = true).assertDoesNotExist()
                compose.onNodeWithText("Include small changes").assertIsOn()
                compose.onNode(hasText("Chromium") and hasAnyAncestor(isDialog())).performClick()
                compose
                    .onNodeWithContentDescription("Captured Chromium page")
                    .assertIsDisplayed()
                    .performTouchInput { doubleClick() }
                compose.onNode(hasText("Gecko") and hasAnyAncestor(isDialog())).performClick()
                compose.onNodeWithContentDescription("Captured Gecko page").assertIsDisplayed()
                compose.onNodeWithText("Back to pages").performClick()
                compose.runOnIdle {
                    assertNull(pair.inspection)
                    assertEquals(1, pair.leader)
                    assertNull(pair.reason)
                    assertTrue(mounts.values.all { it.touches.isEmpty() })
                }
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
                compose.runOnIdle {
                    pair.mirror()
                    assertTrue(pair.mirrors)
                }
                rest(pair)
                compose.runOnIdle {
                    mismatch = true
                    pair.gesture(0, ComparisonAction.PRESS, 0.32, 0.51)
                    pair.gesture(0, ComparisonAction.RELEASE, 0.32, 0.51)
                }
                compose.onNodeWithText("Marked action").assertIsDisplayed()
                compose.onNodeWithText("No match yet").assertIsDisplayed()
                compose.onRoot().saveScreen("$screen-mismatch")
                compose.onNodeWithText("Mirroring").assertIsDisplayed()
                option("Use separately", "Mirroring")
                compose.onNodeWithText("Marked action").assertDoesNotExist()
                mismatch = false
                compose.onNodeWithText("Separate").assertIsDisplayed()
                compose.onNodeWithContentDescription("Compare pixels").assertDoesNotExist()
                compose.onNodeWithText("Gecko").assertIsNotEnabled()
                compose.runOnIdle {
                    pair.pages[0].committed("https://lake.example/redirected", true)
                }
                compose.onRoot().saveScreen("$screen-diverged")
                option("Return to start", "Separate")
                compose.onNodeWithText("Return to the starting page?").assertIsDisplayed()
                compose.onNode(isDialog()).saveScreen("$screen-return")
                compose.onNodeWithText("Cancel").performClick()
                compose.runOnIdle { assertTrue(chromium.loads.isEmpty() && gecko.loads.isEmpty()) }
                option("Return to start", "Separate")
                compose
                    .onNode(hasText("Return to start") and hasAnyAncestor(isDialog()))
                    .assertIsDisplayed()
                    .performClick()
                compose.runOnIdle {
                    assertEquals(listOf(start.url), chromium.loads)
                    assertEquals(listOf(start.url), gecko.loads)
                    assertTrue(pair.separate)
                    assertFalse(pair.ready)
                    pair.pages.forEach {
                        it.started()
                        it.committed(start.url, true)
                        it.finished(true)
                    }
                    assertTrue(pair.ready)
                    assertTrue(pair.separate)
                }
                compose.runOnIdle {
                    pair.pages[1].userInput()
                    pair.pages[1].back = true
                }
                compose.onNodeWithContentDescription("Back in Gecko").performClick()
                compose.onNodeWithText("Leave the Gecko page?").assertIsDisplayed()
                compose.onNodeWithText("Cancel").performClick()
                compose.runOnIdle { assertEquals(listOf(false, true), gecko.travels) }
                compose.onNodeWithContentDescription("Back in Gecko").performClick()
                compose.onNodeWithText("Go back").performClick()
                compose.runOnIdle {
                    assertEquals(listOf(false, true, false), gecko.travels)
                    assertEquals(listOf(false), chromium.travels)
                    pair.pages[1].back = false
                }
                option("Follow", "Separate")
                compose.onNodeWithContentDescription("Close comparison").performClick()
                compose.onNodeWithText("Cancel").performClick()
                compose.runOnIdle { assertSame(pair, state.comparing) }
                compose.onNodeWithContentDescription("Restart both").performClick()
                compose.onNodeWithText("Restart").performClick()
                compose.runOnIdle { runBlocking { state.drain() } }
                compose.onNodeWithText("Following").assertIsDisplayed()
                val fresh = state.comparing!!
                assertNotSame(pair, fresh)
                assertEquals(0, fresh.leader)
                assertTrue(fresh.pages.all { it.sites === original.sites && it.url == start.url })
                val dead = if (screen == "compare-fold") 0 else 1
                val stopped = fresh.pages[dead]
                val survivor = fresh.pages[1 - dead]
                compose.runOnIdle {
                    survivor.userInput()
                    stopped.committed("https://lake.example/redirected", true)
                    stopped.failure = "${stopped.engine} stopped."
                    stopped.finished(false)
                    stopped.comparison!!.close()
                    stopped.driver!!.close()
                }
                compose.runOnIdle {
                    assertEquals(views[1 - dead], mounts.getValue(survivor).viewport)
                }
                compose
                    .onNodeWithText(if (dead == fresh.leader) "Not loaded" else "Following")
                    .assertIsDisplayed()
                compose.onNodeWithText("Retry ${stopped.engine}").assertIsDisplayed()
                compose.onRoot().saveScreen("$screen-retry")
                compose.onNodeWithText("Retry ${stopped.engine}").performClick()
                compose.runOnIdle { runBlocking { state.drain() } }
                compose.onNodeWithText("Following").assertIsDisplayed()
                compose.runOnIdle {
                    assertSame(fresh, state.comparing)
                    assertSame(survivor, fresh.pages[1 - dead])
                    assertTrue(survivor.edited)
                    assertFalse(mounts.getValue(survivor).closed)
                    assertFalse(stopped.alive)
                    assertTrue(mounts.getValue(stopped).closed)
                    val replacement = fresh.pages[dead]
                    assertTrue(replacement.muted)
                    assertFalse(replacement.edited)
                    assertEquals(start.url, replacement.url)
                    assertSame(stopped.sites, replacement.sites)
                    assertTrue(fresh.ready)
                    state.retryComparisonPage(fresh, stopped)
                    runBlocking { state.drain() }
                    assertSame(replacement, fresh.pages[dead])
                }
                compose.onNodeWithText("Following").assertIsDisplayed()
                compose.onNodeWithContentDescription("Close comparison").performClick()
                compose.onNodeWithText("Discard").performClick()
                compose.runOnIdle {
                    assertNull(state.comparing)
                    assertTrue(pair.pages.all { !it.alive && mounts.getValue(it).closed })
                    assertSame(original, state.current)
                    assertFalse(mounts.getValue(original).closed)
                    assertTrue(original.visible)
                    assertEquals(start, core.currentVisit(start.id))
                    assertEquals(1, core.sidebar().rows.size)
                }
                val reopened = openComparison()
                compose.runOnIdle {
                    assertTrue(reopened.pages.all { it.sites === original.sites })
                    assertSame(original, state.current)
                    // Clearing the site data of a Space ends everything that uses it.
                    state.clearSites()
                    runBlocking { state.drain() }
                    assertNull(state.comparing)
                    assertTrue(reopened.pages.none { it.alive })
                    assertNotSame(original.sites, state.sites)
                }
            } finally {
                activity.pause().stop().destroy()
                state.close()
            }
        }
    }

    // The page clock and the core each have a time of their own.
    private fun rest(pair: MobileComparison) {
        val deadline = System.nanoTime() + 20_000_000_000L
        while (pair.ticking) {
            assertTrue(System.nanoTime() < deadline)
            ShadowSystemClock.advanceBy(Duration.ofMillis(40))
            compose.mainClock.advanceTimeBy(40)
            Thread.sleep(10)
        }
        compose.waitForIdle()
    }

    @Test
    fun aPaneThatFallsBehindNeverPausesTheOther() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val mounts = mutableMapOf<MobileTab, TestComparisonEngine>()
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.openUrl("", "https://lake.example/compare")
            val state = BrowserState(core, profiles = true)
            try {
                state.select(start.id)
                runBlocking { state.drain() }
                val actions =
                    MobileActions(
                        canLinkInput = { true },
                        factory = { page ->
                            page.started()
                            page.committed(page.url, true)
                            page.finished(true)
                            page.comparison?.let { channel ->
                                channel.connect(page) { raw ->
                                    val query = JSONObject(raw)
                                    if (query.optString("purpose") != "Viewport") {
                                        val result = hit(query.getString("at"), page = page.engine.ordinal)
                                        channel.receive(
                                            page,
                                            """{"id":${query.getLong("id")},"result":$result}""",
                                        )
                                    }
                                }
                            }
                            TestComparisonEngine(page.engine == Engine.Gecko).also {
                                mounts[page] = it
                            }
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
                compose.onNodeWithText("Lead with Gecko").performClick()
                compose.runOnIdle { runBlocking { state.drain() } }
                compose.onNodeWithText("Following").assertIsDisplayed()
                val pair = state.comparing!!
                assertEquals(1, pair.leader)
                val history = core.recent()
                fun route(pane: Int, step: Int) = compose.runOnIdle {
                    pair.pages[pane].committed("https://lake.example/step$step", true)
                }

                for (leader in listOf(1, 0)) {
                    compose.runOnIdle { pair.chooseLeader(leader) }
                    assertEquals(leader, pair.leader)
                    rest(pair)
                    val step = 2 - leader
                    val other = pair.pages[1 - leader]
                    route(leader, step)
                    compose.onNodeWithText("Catching up").assertIsDisplayed()
                    compose.onNodeWithText("Following").assertIsDisplayed()
                    compose.runOnIdle {
                        pair.gesture(leader, ComparisonAction.PRESS, 0.3, 0.4)
                        pair.gesture(leader, ComparisonAction.RELEASE, 0.3, 0.4)
                        // The leading page never waits for the other one.
                        assertEquals(2, mounts.getValue(pair.pages[leader]).touches.size)
                        assertNull(pair.reason)
                    }
                    rest(pair)
                    compose.runOnIdle {
                        assertEquals(
                            listOf("https://lake.example/step$step"),
                            mounts.getValue(other).loads,
                        )
                        mounts.values.forEach {
                            it.touches.clear()
                            it.loads.clear()
                        }
                    }
                    route(1 - leader, step)
                    compose.onNodeWithText("Catching up").assertDoesNotExist()
                    compose.runOnIdle {
                        assertTrue(pair.ready)
                        assertNull(pair.reason)
                    }
                }
                compose.runOnIdle {
                    assertEquals(start, core.currentVisit(start.id))
                    assertEquals(1, core.sidebar().rows.size)
                    assertEquals(history, core.recent())
                }
            } finally {
                activity.pause().stop().destroy()
                state.close()
            }
        }
    }
}
