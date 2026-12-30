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
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(BrowserTestRunner::class)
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
        if (app.packageName == "app.mellownext.checks") {
            assertTrue(activities.none { it.startsWith("app.mellownext.lab.") })
            val launch = app.packageManager.getLaunchIntentForPackage(app.packageName)
            assertEquals(SiteCheckActivity::class.java.name, launch?.component?.className)
        } else {
            assertTrue(activities.contains(PreviewActivity::class.java.name))
        }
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
    fun previewVideoLeavesOnBackOrNavigationWithoutKeepingTheRedirect() {
        val link = checkNotNull(webAddress("https://docs.test/first"))
        val navigation = PreviewNavigation(link)
        var exits = 0
        fun enter(visible: Boolean = true) = navigation.presentation(true, visible) { exits++ }
        enter()
        assertNull(navigation.fullScreenOrigin)
        navigation.arrive("https://lake.test/film?part=4")
        navigation.finish(true)
        enter(visible = false)
        assertEquals(2, exits)
        enter()
        assertEquals("https://lake.test", navigation.fullScreenOrigin)
        navigation.arrive("https://lake.test/film#credits")
        assertTrue(navigation.exitFullScreen())
        assertFalse(navigation.exitFullScreen())
        assertEquals(3, exits)
        assertEquals(link, navigation.offer)
        enter()
        navigation.presentation(false, true) { fail() }
        assertFalse(navigation.exitFullScreen())
        enter()
        navigation.begin()
        assertEquals(4, exits)
        assertNull(navigation.fullScreenOrigin)
        assertNull(navigation.offer)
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
    fun displayedOfferDoesNotFollowAReplacementSession() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val offered = OfferedLink()
        val root = screen.get().cacheDir
        val first = Session.open(root.resolve("source").path, null)
        val second = Session.open(root.resolve("replacement").path, null)
        val session = androidx.compose.runtime.mutableStateOf(first)
        val visible = androidx.compose.runtime.mutableStateOf(false)
        val address = requireNotNull(webAddress("https://docs.test/private"))
        try {
            screen.get().setContent {
                if (visible.value) {
                    offered.ForSession(session.value) { offer ->
                        androidx.compose.material3.Text(offer.address.url)
                    }
                }
            }
            // A new offer can wait for initial session startup.
            compose.runOnIdle { offered.offer(address) }
            compose.runOnIdle { visible.value = true }
            compose.onNodeWithText(address.url).assertIsDisplayed()
            compose.runOnIdle { visible.value = false }
            compose.runOnIdle { visible.value = true }
            compose.onNodeWithText(address.url).assertIsDisplayed()
            compose.runOnIdle { session.value = second }
            compose.waitForIdle()
            compose.onNodeWithText(address.url).assertDoesNotExist()
            assertNull(offered.pending)
            // An offer not yet displayed can be claimed by the newly opened session.
            compose.runOnIdle {
                visible.value = false
                offered.offer(address)
                session.value = first
                session.value = second
                visible.value = true
            }
            compose.onNodeWithText(address.url).assertIsDisplayed()
        } finally {
            screen.pause().stop().destroy()
            first.close()
            second.close()
        }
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
    fun reviewingIsolatedFoldersCanBeCancelledWithoutSwitchingOrOpeningAnyPage() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val app = screen.get().application as LabApplication
        val root = app.profiles.open()
        val target =
            root.createIsolated("Field notes").use { child ->
                child.perform(Action.NEW_FOLDER, child.sidebar().spaceId, "Surveys")
            }
        val state = BrowserState(root)
        val window = BrowserPartitions(state)
        val link = requireNotNull(webAddress("https://docs.test/report"))
        try {
            state.open("https://lake.test")
            runBlocking { state.drain() }
            val draft = requireNotNull(state.current)
            draft.userInput()
            screen.get().setContent {
                MellowTheme("Mist") {
                    app.offered.pending?.let { offer ->
                        androidx.compose.runtime.key(offer) {
                            KeepDialog(window.current, offer.address, app.offered::clear, window)
                        }
                    }
                }
            }
            fun review() {
                compose.runOnIdle { app.offered.offer(link) }
                compose.onNodeWithText("Field notes").performClick()
                compose.waitUntil(7500) {
                    compose.onAllNodesWithText("Surveys").fetchSemanticsNodes().isNotEmpty()
                }
            }
            review()
            compose.onNodeWithText("Cancel").performClick()
            compose.waitForIdle()
            assertSame(state, window.current)
            assertSame(draft, state.current)
            val child = window.states.last()
            assertTrue(child.tabs.isEmpty())
            assertTrue(child.side.rows.single().folder)
            review()
            compose.onNodeWithText("Surveys").performClick()
            compose.waitForIdle()
            runBlocking { child.drain() }
            assertSame(child, window.current)
            assertEquals(target, child.row?.parentId)
            assertEquals(link.url, child.row?.url)
            val opened = requireNotNull(child.current)
            assertEquals(Engine.Chromium, opened.engine)
            assertEquals(child.sites!!.webView, opened.partition?.profile)
            assertNotEquals(state.sites!!.webView, opened.partition?.profile)
            assertTrue(root.findTabs("", "docs.test", 10u).isEmpty())
            assertTrue(root.recent().isEmpty())

            val home = state.side.spaceName
            val second = requireNotNull(webAddress("https://woods.test/new"))
            compose.runOnIdle { app.offered.offer(second) }
            compose.onNodeWithText(home).performClick()
            compose.onNodeWithText("Keep in this Space").performClick()
            compose.waitForIdle()
            runBlocking { state.drain() }
            assertSame(state, window.current)
            assertTrue(draft.alive)
            assertEquals(second.url, state.row?.url)
            assertTrue(child.core.findTabs("", "woods.test", 10u).isEmpty())
        } finally {
            window.close()
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun theEndOfALongAddressIsAvailableBeforeChoosingASpace() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val app = screen.get().application as LabApplication
        val state = BrowserState(app.profiles.open())
        val link = requireNotNull(webAddress("https://docs.test/report?ref=" + "file".repeat(145)))
        try {
            screen.get().setContent {
                MellowTheme("Mist") { KeepDialog(state, link, {}) }
            }
            val address = compose.onNodeWithText(link.url)
            address.assertIsDisplayed().assert(hasScrollAction())
            address.performTouchInput { swipeUp() }
            compose.onNodeWithText(state.side.spaceName).performClick()
            compose.onNodeWithText("Keep in this Space").assertIsDisplayed()
            compose.onNodeWithText("Cancel").assertIsDisplayed()
        } finally {
            state.close()
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun aProtectedReviewIsConfinedToTheUnlockedSession() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val app = screen.get().application as LabApplication
        val root = app.profiles.open()
        root.createSpace("Public")
        val link = requireNotNull(webAddress("https://notes.test/review"))
        val child = root.createProtected(root.beginProtected(), "by the tall pines at dawn")
        val folder = child.perform(Action.NEW_FOLDER, child.sidebar().spaceId, "Journal")
        val state = BrowserState(child)
        try {
            screen.get().setContent {
                MellowTheme("Mist") {
                    app.offered.link?.let { KeepDialog(state, it, app.offered::clear) }
                }
            }
            compose.runOnIdle { app.offered.offer(link) }
            compose.onNodeWithText("All Spaces").assertDoesNotExist()
            compose.onNodeWithText("Public").assertDoesNotExist()
            compose.onNodeWithText("Journal").performClick()
            compose.waitForIdle()
            runBlocking { state.drain() }
            assertEquals(folder, state.row?.parentId)
            assertEquals(link.url, state.current?.url)
            assertEquals(Engine.Gecko, state.current?.engine)
            assertNotNull(state.current?.privateContext)
            assertTrue(root.findTabs("", "notes.test", 10u).isEmpty())
            assertTrue(root.recent().isEmpty())
        } finally {
            state.close()
            child.lock()
            child.close()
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

    @Test
    fun aLinkDeliveredToARestoredPreviewOpensInsteadOfClosingWithIt() {
        fun restored() =
            Robolectric.buildActivity(
                    PreviewActivity::class.java,
                    incomingFromApp("https://docs.test/first"),
                )
                .create(android.os.Bundle())
        // Android recreates a reclaimed Preview from its saved state and its
        // first intent. Without a new link it must close without reopening.
        val stale = restored().start().resume()
        try {
            assertTrue(stale.get().isFinishing)
            assertNull(stale.get().intent.data)
        } finally {
            stale.destroy()
        }
        // A link from another app reaches the recreated Activity between
        // onStart and onResume, and only if onCreate left it open.
        val screen = restored()
        try {
            assertFalse(screen.get().isFinishing)
            screen.start().newIntent(incomingFromApp("https://docs.test/second")).resume()
            assertFalse(screen.get().isFinishing)
            assertNull(screen.get().intent.data)
        } finally {
            screen.destroy()
        }
    }
}
