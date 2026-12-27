package app.mellownext.lab

import android.content.Context
import android.view.View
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
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(BrowserTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w412dp-h880dp-mdpi")
class MobileWindowTest {
    @get:Rule val compose = createEmptyComposeRule()
    @get:Rule val folder = TemporaryFolder()

    private fun window(
        theme: String = "Mist",
        right: Boolean = false,
        factory: (MobileTab) -> NativePage = { error("Unexpected load") },
        test: BrowserState.() -> Unit,
    ) {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val state = core.collection()
            try {
                state.home()
                state.preferences { it.copy(appearance = theme, rightSide = right) }
                runBlocking { state.drain() }
                val actions = MobileActions(factory = factory)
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

    private class Surface : NativePage {
        var attached = 0
        var releases = 0
        var closed = false

        override fun attach(context: Context): View = View(context).also { attached++ }

        override fun release(view: View) {
            releases++
        }

        override fun present(visible: Boolean, focused: Boolean) = Unit

        override fun close() {
            closed = true
        }

        override fun back() = Unit

        override fun forward() = Unit

        override fun stop() = Unit

        override fun go(url: String) = Unit

        override fun reload() = Unit

        override fun find(text: String, backward: Boolean) = Unit
    }

    @Test
    fun pagesCanRequestOnlyTheReadOnlyAndroidDocumentPicker() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.openUrl("", "https://water.example/upload?token=redacted")
            val state = BrowserState(core)
            val activity = screen.get()
            val shadow = org.robolectric.Shadows.shadowOf(activity)
            try {
                state.select(start.id)
                runBlocking { state.drain() }
                val actions = MobileActions(factory = { Surface() })
                activity.setContent {
                    MellowTheme("Dusk") { MobileWindow(state, actions, Modifier.fillMaxSize()) }
                }
                val responses = mutableListOf<List<java.io.File>?>()
                val files = compose.runOnIdle {
                    val tab = state.current!!
                    tab.committed(start.url, true)
                    tab.finished(true)
                    tab.uploads.userGesture()
                    assertNotNull(tab.uploads.offer(true) { responses += it })
                    tab.uploads
                }
                compose.onNodeWithText("https://water.example").assertIsDisplayed()
                compose.onNodeWithText("token=redacted", substring = true).assertDoesNotExist()
                assertNull(shadow.nextStartedActivityForResult)
                compose.mainClock.advanceTimeBy(300)
                compose.onNodeWithText("Choose files…").performClick()
                val intent = shadow.nextStartedActivityForResult.intent
                assertEquals(android.content.Intent.ACTION_OPEN_DOCUMENT, intent.action)
                assertTrue(intent.hasCategory(android.content.Intent.CATEGORY_OPENABLE))
                assertTrue(
                    intent.getBooleanExtra(android.content.Intent.EXTRA_ALLOW_MULTIPLE, false)
                )
                assertEquals(
                    0,
                    intent.flags and android.content.Intent.FLAG_GRANT_WRITE_URI_PERMISSION,
                )
                assertEquals(
                    0,
                    intent.flags and android.content.Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION,
                )
                assertNull(intent.data)
                assertNull(intent.clipData)
                compose.runOnIdle {
                    shadow.receiveResult(
                        intent,
                        android.app.Activity.RESULT_CANCELED,
                        android.content.Intent(),
                    )
                }
                compose.waitForIdle()
                assertNull(files.current)
                assertNull(responses.single())
                val request = compose.runOnIdle {
                    files.userGesture()
                    val r = requireNotNull(files.offer(true) { responses += it })
                    assertTrue(files.choose(r))
                    runBlocking {
                        assertTrue(
                            files.read(r, 2, { folder.newFolder() }) { i ->
                                val name = listOf("Ridge notes.txt", "Glacier trail.csv")[i]
                                OpenedFile(name, 6, "sample".byteInputStream())
                            }
                        )
                    }
                    r
                }
                compose.onNodeWithText("Ridge notes.txt").assertIsDisplayed()
                compose.onNodeWithText("Glacier trail.csv").assertIsDisplayed()
                compose.onNodeWithText("https://water.example").assertIsDisplayed()
                assertEquals(1, responses.size)
                compose.mainClock.advanceTimeBy(300)
                compose.onNode(isDialog()).saveScreen("upload")
                compose.onNodeWithText("Share files").performClick()
                compose.waitForIdle()
                assertFalse(files.share(request))
                assertEquals(2, responses.size)
                assertEquals(listOf("sample", "sample"), responses.last()?.map { it.readText() })
                assertEquals(start, core.currentVisit(start.id))
            } finally {
                screen.pause().stop().destroy()
                state.close()
            }
        }
    }

    @Test
    fun filePickerReceivesOnlyAReviewedName() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val source = core.openUrl("", "https://water.example")
            val state = BrowserState(core)
            val activity = screen.get()
            val shadow = org.robolectric.Shadows.shadowOf(activity)
            val bytes = "mountain weather observations".byteInputStream()
            try {
                state.select(source.id)
                runBlocking { state.drain() }
                val actions = MobileActions(factory = { Surface() })
                activity.setContent {
                    MellowTheme("Dusk") {
                        MobileWindow(state, actions, Modifier.fillMaxSize())
                    }
                }
                compose.waitForIdle()
                compose.runOnIdle {
                    val response =
                        org.mozilla.geckoview.WebResponse.Builder(
                                "https://water.example/file?secret=redacted"
                            )
                            .statusCode(200)
                            .header(
                                "Content-Disposition",
                                "attachment; filename=\"Weather notes.txt\"",
                            )
                            .header("Content-Length", bytes.available().toString())
                            .body(bytes)
                            .build()
                    state.downloads.offer(state.current!!, response)
                }
                compose.onNodeWithText("Weather notes.txt").assertIsDisplayed()
                compose.onNodeWithText("https://water.example").assertIsDisplayed()
                compose.onRoot().saveScreen("download")
                assertNull(shadow.nextStartedActivityForResult)
                compose.onNodeWithText("Choose location…").performClick()
                val intent = shadow.nextStartedActivityForResult.intent
                assertEquals(android.content.Intent.ACTION_CREATE_DOCUMENT, intent.action)
                assertEquals(
                    "Weather notes.txt",
                    intent.getStringExtra(android.content.Intent.EXTRA_TITLE),
                )
                assertNull(intent.data)
                assertNull(intent.clipData)
                compose.runOnIdle {
                    shadow.receiveResult(
                        intent,
                        android.app.Activity.RESULT_CANCELED,
                        android.content.Intent(),
                    )
                }
                compose.waitForIdle()
                assertNull(state.downloads.active)
                assertEquals(29, bytes.available())
                assertEquals(source, core.currentVisit(source.id))
            } finally {
                screen.pause().stop().destroy()
                state.close()
            }
        }
    }

    @Test
    fun pageRepliesNeverEnterFinderOrHistory() =
        window(factory = { Surface() }) {
            compose.runOnIdle {
                open("https://lake.test:8443/path")
                runBlocking { drain() }
            }
            val replies = mutableListOf<String?>()
            val page = compose.runOnIdle {
                val page = current!!
                page.committed(page.url, true)
                page.finished(true)
                runBlocking { drain() }
                assertTrue(page.focused)
                assertNotNull(
                    page.questions.offer(
                        QuestionKind.Prompt,
                        page.url,
                        "Name the lookout",
                        "Hill",
                    ) {
                        replies += it
                    }
                )
                page
            }
            compose.onNodeWithText("https://lake.test:8443").assertIsDisplayed()
            compose.onNodeWithText("Name the lookout").assertIsDisplayed()
            compose.onNode(hasSetTextAction()).performTextReplacement("Willow pass")
            compose.mainClock.advanceTimeBy(300)
            compose.onNodeWithText("OK").assertIsEnabled().performClick()
            compose.onNodeWithText("Name the lookout").assertDoesNotExist()
            compose.runOnIdle {
                assertEquals(listOf("Willow pass"), replies)
                assertNotNull(
                    page.questions.offer(QuestionKind.Confirm, page.url, "Save?") { replies += it }
                )
            }
            compose.onNodeWithText("Cancel").performClick()
            compose.runOnIdle {
                assertEquals(listOf("Willow pass", null), replies)
                assertTrue(core.findTabs("", "Willow pass", 10u).isEmpty())
                assertEquals(1, core.recent().size)
                assertFalse(
                    core.recent().any { "Willow pass" in it.title || "Willow pass" in it.url }
                )
                page.questions.userGesture()
                assertNotNull(
                    page.questions.offer(QuestionKind.Alert, page.url, "Notice") { replies += it }
                )
            }
            compose.onNodeWithText("Notice").assertIsDisplayed()
            compose.runOnIdle { page.started() }
            compose.onNodeWithText("Notice").assertDoesNotExist()
            compose.runOnIdle { assertEquals(listOf("Willow pass", null, null), replies) }
        }

    @Test
    fun candidateAttachesOnceWhileTheOriginalRemainsAvailable() =
        window(factory = { Surface() }) {
            compose.runOnIdle {
                open("https://lake.test")
                runBlocking { drain() }
            }
            val original = compose.runOnIdle { current!!.driver as Surface }
            compose.runOnIdle {
                action(Action.TAB_ENGINE, selected, "Chromium")
                runBlocking { drain() }
            }
            compose.onNodeWithText("Cancel").assertIsDisplayed().performClick()
            compose.runOnIdle {
                assertNull(replacement)
                assertFalse(original.closed)
                assertEquals(0, original.releases)
                action(Action.TAB_ENGINE, selected, "Chromium")
                runBlocking { drain() }
            }
            compose.onNodeWithText("Opening in Chromium…").assertIsDisplayed()
            val candidate = compose.runOnIdle {
                val page = requireNotNull(replacement)
                assertFalse(page.focused)
                assertSame(original, current!!.driver)
                page.committed(page.url, true)
                page.finished(true)
                page.driver as Surface
            }
            compose.runOnIdle { runBlocking { drain() } }
            compose.runOnIdle {
                assertSame(candidate, current!!.driver)
                assertEquals(1, candidate.attached)
                assertEquals(0, candidate.releases)
                assertEquals(1, original.releases)
                assertTrue(original.closed)
                assertTrue(current!!.focused)
            }
        }

    @Test
    fun chooseAnOlderClosedTabInHistory() =
        window(factory = { Surface() }) {
            val notes = core.openUrl(side.spaceId, "https://hike.example/notes")
            core.closeTab(notes.id)
            val newer = core.openUrl(side.spaceId, "https://hike.example/weather")
            core.closeTab(newer.id)
            compose.runOnIdle {
                observe()
                show(Card.History)
            }
            compose.waitUntil(5000) {
                compose.onAllNodesWithText("Closed").fetchSemanticsNodes().isNotEmpty()
            }
            compose.onNodeWithText("Closed").performClick()
            compose.onNodeWithText(notes.url).assertIsDisplayed()
            compose.onRoot().saveScreen("closed")
            compose.onNodeWithText(notes.url).performClick()
            compose.runOnIdle {
                runBlocking { drain() }
                assertEquals(notes.url, current?.url)
                assertNotEquals(notes.id, selected)
                assertEquals(newer.url, core.savedTabs(side.spaceId).single().url)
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
    fun aLongPressTransfersTheAddressAfterExplicitReviewWithoutLoadingTheSite() =
        window("Dusk") {
            core.createIsolated("Workshop").use { workshop ->
                val original = side.rows.single { it.title == "Firefox Source Docs" }
                compose.onNodeWithContentDescription("Show sidebar").performClick()
                compose.onNodeWithText(original.title).performTouchInput { longClick() }
                compose.onNodeWithText("Move to…").performScrollTo().performClick()
                compose.onNodeWithText("Workshop").performScrollTo().performClick()
                compose.runOnIdle { runBlocking { drain() } }

                compose.onNodeWithText("Move only the address?").assertIsDisplayed()
                compose.onNodeWithText(original.url).assertIsDisplayed()
                compose.onRoot().saveScreen("move")
                assertTrue(workshop.sidebar().rows.isEmpty())
                compose.onNodeWithText("Move address").performScrollTo().performClick()
                compose.runOnIdle {
                    runBlocking { drain() }
                    assertNull(side.item(original.id))
                    assertEquals(original.url, workshop.sidebar().rows.single().url)
                    assertFalse(tabs.containsKey(original.id))
                }
            }
        }

    @Test
    fun reviewPinSelectionAndInspectTheSavedSidebar() =
        window("Dusk") {
            compose.runOnIdle { runBlocking { imports.review { zenSource.byteInputStream() } } }
            compose.onNodeWithText("Import from Zen").assertIsDisplayed()
            compose.onNodeWithText("Current").performClick()
            compose.onRoot().saveScreen("zen")
            compose.onNodeWithText("Import").performClick()
            compose.runOnIdle {
                runBlocking { drain() }
                assertEquals("Travel journal", side.spaceName)
                assertEquals("https://lake.test/next", side.essentials.last().url)
                assertTrue(selected.isBlank())
                assertTrue(revealing)
                message = null
            }
            compose.onNodeWithText("Marble Ridge").assertIsDisplayed()
            compose.onNodeWithContentDescription("Mellow Next menu").performClick()
            compose.onNodeWithText("Settings").performClick()
            compose.onNodeWithText("Sidebar before import").performScrollTo().performClick()
            compose.runOnIdle { runBlocking { drain() } }
            compose.onNodeWithText("Personal").assertIsDisplayed()
            compose.onRoot().saveScreen("zen-backup")
            compose.onNodeWithText("Delete copy…").performClick()
            compose.onNodeWithText("Cancel").performClick()
            compose.runOnIdle { assertNotNull(imports.copy) }
            compose.onNodeWithText("Done").performClick()
            compose.runOnIdle { assertFalse(imports.showing) }
        }

    @Test
    fun replacingTheSpaceListKeepsTheSidebarOnTheSelectedSpace() = window {
        compose.onNodeWithContentDescription("Show sidebar").performClick()
        val original = side.spaceId
        repeat(3) { i ->
            val title = "Notebook $i"
            val id = compose.runOnIdle {
                val added = core.createSpace(title)
                observe()
                added
            }
            compose.waitForIdle()
            assertEquals(original, side.spaceId)
            compose.runOnIdle { changeSpace(id) }
            compose.onNodeWithText(title).assertIsDisplayed()
            compose.runOnIdle {
                changeSpace(original)
                core.removeSpace(id)
                observe()
            }
            compose.waitForIdle()
            assertEquals(original, side.spaceId)
            assertFalse(side.spaces.any { it.id == id })
        }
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
