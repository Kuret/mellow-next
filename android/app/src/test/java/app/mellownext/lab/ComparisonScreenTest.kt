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
import kotlinx.coroutines.*
import org.json.JSONObject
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

    @Test @Config(qualifiers = "w320dp-h720dp-mdpi") fun narrow() = show("compare-narrow")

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
            var mismatch = false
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
                                    } else if (mismatch) {
                                        val id = query.getLong("id")
                                        val at = query.getJSONObject("at")
                                        val result =
                                            if (page.engine == Engine.Gecko) """{"Err":"Control"}"""
                                            else
                                                """{"Ok":{"at":$at,"target":{"page":[1,2],"node":[3,4],"focus":[5,6],"within":$at,"offset":0}}}"""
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
                    compose.onNodeWithText("twice", substring = true).assertIsDisplayed()
                    compose.onNodeWithText("Lead with Gecko").performClick()
                    compose.runOnIdle { runBlocking { state.drain() } }
                    compose.onNodeWithText("Linked input").assertIsDisplayed()
                    return state.comparing!!
                }
                val pair = openComparison()
                assertEquals(1, pair.leader)
                assertFalse(original.visible)
                assertEquals(3, mounts.size)
                assertTrue(pair.pages.all { it.sites?.testing == true && it.muted })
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
                val sample = "Insert “Café 42”"
                if (compose.onAllNodesWithText(sample).fetchSemanticsNodes().isEmpty())
                    compose.onNodeWithText("Linked input").performClick()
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
                compose.runOnIdle { pair.interrupt(1, ComparisonPause.SENSITIVE) }
                compose
                    .onNodeWithText("Use each pane separately", substring = true)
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
                compose
                    .onNodeWithText("Only Gecko went back.", substring = true)
                    .assertIsDisplayed()
                compose.onNodeWithText("Independent").assertIsDisplayed()
                compose.runOnIdle {
                    assertSame(pair, state.comparing)
                    assertEquals(listOf(false), gecko.travels)
                    assertTrue(chromium.travels.isEmpty())
                    pair.pages[1].back = false
                    pair.pages[1].forward = true
                }
                compose.onRoot().saveScreen("$screen-history")
                if (screen == "compare-fold") {
                    compose
                        .onNodeWithText("Only Gecko went back.", substring = true)
                        .performTouchInput { click() }
                    compose.runOnIdle {
                        assertNull(pair.historyNote)
                        assertTrue(chromium.touches.isEmpty() && gecko.touches.isEmpty())
                    }
                } else compose.mainClock.advanceTimeBy(4200)
                compose.onNodeWithText("went back", substring = true).assertDoesNotExist()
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
                compose.onNodeWithText("Linked input").assertIsDisplayed()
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
                    mismatch = true
                    pair.gesture(0, ComparisonAction.PRESS, 0.32, 0.51)
                    mismatch = false
                }
                compose.onNodeWithText("Marked action").assertIsDisplayed()
                compose.onNodeWithText("No matching control").assertIsDisplayed()
                compose.onRoot().saveScreen("$screen-mismatch")
                compose.onNodeWithText("Input paused").assertIsDisplayed()
                compose.runOnIdle {
                    assertTrue(
                        state.shortcut(
                            KeyEvent(
                                3L,
                                4L,
                                KeyEvent.ACTION_DOWN,
                                KeyEvent.KEYCODE_D,
                                0,
                                KeyEvent.META_CTRL_ON,
                            )
                        )
                    )
                }
                compose.onNodeWithText("Back to pages").performClick()
                compose.runOnIdle {
                    assertEquals(ComparisonPause.CONTROL, pair.reason)
                    assertNull(pair.inspection)
                }
                compose.onNodeWithText("Gecko").assertIsNotEnabled()
                fun option(label: String, status: String) {
                    if (compose.onAllNodesWithText(label).fetchSemanticsNodes().isEmpty())
                        compose.onNodeWithText(status).performClick()
                    compose.onNodeWithText(label).assertIsDisplayed().performClick()
                }
                option("Use separately", "Input paused")
                compose.onNodeWithText("Marked action").assertDoesNotExist()
                compose.onNodeWithText("Independent").assertIsDisplayed()
                compose.onNodeWithContentDescription("Compare pixels").assertDoesNotExist()
                compose.onNodeWithText("Gecko").assertIsNotEnabled()
                compose.runOnIdle {
                    pair.pages[0].committed("https://lake.example/redirected", true)
                }
                compose.onRoot().saveScreen("$screen-diverged")
                option("Return to start", "Different addresses")
                compose.onNodeWithText("Return to the starting page?").assertIsDisplayed()
                compose.onNode(isDialog()).saveScreen("$screen-return")
                compose.onNodeWithText("Cancel").performClick()
                compose.runOnIdle { assertTrue(chromium.loads.isEmpty() && gecko.loads.isEmpty()) }
                option("Return to start", "Different addresses")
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
                compose
                    .onNodeWithText("Input stays separate.", substring = true)
                    .assertIsDisplayed()
                compose.runOnIdle {
                    assertEquals(views[1 - dead], mounts.getValue(survivor).viewport)
                }
                compose.onNodeWithText("Retry ${stopped.engine}").assertIsDisplayed()
                compose.onRoot().saveScreen("$screen-retry")
                compose.onNodeWithText("Retry ${stopped.engine}").performClick()
                compose.runOnIdle { runBlocking { state.drain() } }
                compose.onNodeWithText("Independent").assertIsDisplayed()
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
                    assertNotEquals(stopped.sites!!.key, replacement.sites!!.key)
                    assertTrue(fresh.ready)
                    // The initial cleanup record still owns the other pane.
                    assertEquals(1, erased.size)
                    state.retryComparisonPage(fresh, stopped, stores)
                    runBlocking { state.drain() }
                    assertSame(replacement, fresh.pages[dead])
                    assertEquals(1, erased.size)
                }
                option("Link", "Independent")
                compose.onNodeWithText("Linked input").assertIsDisplayed()
                compose.onNodeWithContentDescription("Close comparison").performClick()
                compose.onNodeWithText("Discard").performClick()
                compose.runOnIdle {
                    assertNull(state.comparing)
                    assertTrue(pair.pages.all { !it.alive && mounts.getValue(it).closed })
                    assertEquals(3, erased.size)
                    assertTrue(fresh.pages.all { it.sites in erased })
                    assertSame(original, state.current)
                    assertFalse(mounts.getValue(original).closed)
                    assertTrue(original.visible)
                    assertEquals(start, core.currentVisit(start.id))
                    assertEquals(1, core.sidebar().rows.size)
                }
                val reopened = openComparison()
                compose.runOnIdle {
                    val webView = reopened.pages[0].sites!!.webView
                    val gecko = reopened.pages[1].sites!!.gecko
                    assertTrue(erased.none { it.webView == webView || it.gecko == gecko })
                    assertSame(original, state.current)
                }
                compose.onNodeWithContentDescription("Close comparison").performClick()
                compose.runOnIdle {
                    assertNull(state.comparing)
                    assertEquals(4, erased.size)
                }
            } finally {
                activity.pause().stop().destroy()
                state.close()
            }
        }
    }

    @Test
    fun repeatedNavigationWhileOneEngineIsLatePausesInsteadOfResettingTheGraceWindow() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val mounts = mutableMapOf<MobileTab, TestComparisonEngine>()
        val queries = mutableListOf<String>()
        val stores =
            ComparisonStores(folder.newFolder(), CoroutineScope(Dispatchers.Unconfined)) { true }
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.openUrl("", "https://lake.example/compare")
            val state = BrowserState(core, profiles = true)
            try {
                state.select(start.id)
                runBlocking { state.drain() }
                val actions =
                    MobileActions(
                        comparisonStores = { stores },
                        factory = { page ->
                            page.started()
                            page.committed(page.url, true)
                            page.finished(true)
                            page.comparison?.let { channel ->
                                channel.connect(page) { raw ->
                                    val query = JSONObject(raw)
                                    if (query.optString("purpose") != "Viewport") queries += raw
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
                compose.onNodeWithText("Linked input").assertIsDisplayed()
                val pair = state.comparing!!
                assertEquals(1, pair.leader)
                val history = core.recent()
                fun route(pane: Int, step: Int) = compose.runOnIdle {
                    pair.pages[pane].committed(
                        "https://lake.example/compare#step$step",
                        true,
                        sameDocument = true,
                    )
                }

                for (leader in listOf(1, 0)) {
                    compose.runOnIdle { pair.chooseLeader(leader) }
                    val step = 2 - leader
                    route(leader, step)
                    compose.onNodeWithText("Checking pages…").assertIsDisplayed()
                    compose.mainClock.advanceTimeBy(300)
                    compose.runOnIdle {
                        assertEquals(leader, pair.leader)
                        assertFalse(pair.ready)
                        assertNull(pair.reason)
                        pair.gesture(leader, ComparisonAction.PRESS, 0.3, 0.4)
                        assertTrue(queries.isEmpty())
                    }
                    route(1 - leader, step)
                    compose.mainClock.advanceTimeBy(600)
                    compose.onNodeWithText("Linked input").assertIsDisplayed()
                }

                // Both pages change again within 540 ms but never match.
                route(0, 3)
                compose.mainClock.advanceTimeBy(300)
                route(0, 4)
                compose.mainClock.advanceTimeBy(150)
                route(1, 3)
                compose.mainClock.advanceTimeBy(150)
                compose.onNodeWithText("Input paused").assertIsDisplayed()
                compose.runOnIdle {
                    assertEquals(ComparisonPause.PAGE, pair.reason)
                    assertEquals(1, pair.problem)
                }
                route(1, 4)
                compose.onNodeWithText("Input paused").assertIsDisplayed()
                compose.runOnIdle {
                    assertTrue(pair.ready)
                    assertEquals(ComparisonPause.PAGE, pair.reason)
                    pair.link(0)
                }
                compose.onNodeWithText("Linked input").assertIsDisplayed()

                // When a full-document navigation finishes before its channel connects, connecting
                // the channel while addresses still diverge must apply the 540 ms divergence
                // window.
                compose.runOnIdle {
                    val fast = pair.pages[0]
                    fast.started()
                    fast.comparison!!.disconnect(fast)
                    fast.committed("https://lake.example/compare/next", true)
                    fast.finished(true)
                }
                compose.mainClock.advanceTimeBy(100)
                compose.runOnIdle {
                    assertNull(pair.reason)
                    pair.pages[0].comparison!!.connect(Any()) { raw ->
                        val query = JSONObject(raw)
                        if (query.optString("purpose") != "Viewport") queries += raw
                    }
                }
                compose.runOnIdle { assertFalse(pair.ready) }
                compose.mainClock.advanceTimeBy(600)
                compose.runOnIdle {
                    assertEquals(ComparisonPause.PAGE, pair.reason)
                    assertEquals(1, pair.problem)
                    assertTrue(queries.isEmpty())
                    assertTrue(mounts.values.all { it.touches.isEmpty() && it.keys.isEmpty() })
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
