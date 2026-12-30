package app.mellownext.lab

import android.content.res.Configuration
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import androidx.core.view.WindowCompat
import app.mellownext.core.Action
import app.mellownext.core.SpaceKind
import app.mellownext.core.webAddress
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(BrowserTestRunner::class)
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
    fun onlyTheUnlockedDestinationCanReadTheLockedSpace() {
        val root = app.profiles.open()
        val document = android.net.Uri.parse("content://test.mellownext/zen-review")
        val provider = org.robolectric.Shadows.shadowOf(app.contentResolver)
        val snapshot =
            zenSource
                .replace("\"locked\":true", "\"name\":\"Field itinerary\",\"locked\":true")
                .replace(
                    "\"zenWorkspace\":\"trip\"",
                    "\"zenWorkspace\":\"trip\",\"userContextId\":4",
                )
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            val owner = screen.get().owner
            compose.waitUntil(10000) {
                org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
                owner.partitions != null && !owner.busy
            }
            provider.registerInputStream(document, snapshot.byteInputStream())
            compose.runOnIdle {
                owner.welcome = false
                val flow = requireNotNull(owner.partitions).root.imports
                kotlinx.coroutines.runBlocking {
                    flow.reviewDocuments(listOf(document), app.contentResolver)
                }
            }
            compose.onNodeWithText("Field itinerary", substring = true).assertDoesNotExist()
            compose.onNodeWithText("Review in a protected Space…").performScrollTo().performClick()
            compose.onNodeWithText("New protected Space").performClick()
            assertNull(org.robolectric.Shadows.shadowOf(screen.get()).nextStartedActivity)
            assertNull(owner.partitions?.root?.imports?.report)
            val fresh = snapshot.byteInputStream()
            provider.registerInputStream(document, fresh)
            val initial = fresh.available()
            assertTrue(initial > 0)
            submit(phrase)
            assertEquals(initial, fresh.available())
            compose.onNodeWithText("Field itinerary", substring = true).assertDoesNotExist()
            submit(phrase)
            waitFor("Container 4")
            assertEquals(0, fresh.available())
            compose.onNodeWithText("Add open tabs…").assertDoesNotExist()
            compose.onRoot().saveScreen("zen-choices")
            compose.onNodeWithText("Locked Space 1 · Field itinerary").performClick()
            waitFor("Import")
            compose.onNodeWithText("Add open tabs…").assertDoesNotExist()
            assertTrue(root.sidebar().rows.isEmpty())
            compose.onNodeWithText("Import").performClick()
            waitFor("Field itinerary")
        } finally {
            screen.pause().stop().destroy()
        }
        assertTrue(root.sidebar().rows.isEmpty())
        val id = root.protectedSpaces().single().id
        root.openProtected(root.beginProtected(), id, phrase).use { space ->
            assertEquals("https://private.test/", space.sidebar().rows.single { !it.folder }.url)
            assertTrue(space.sidebar().essentials.isEmpty())
            assertNotNull(space.beforeImport(""))
            space.lock()
        }
        assertNull(root.beforeImport(""))
    }

    @Test
    fun twoFileProtectedHandoffReReadsBothAfterUnlockAndNeverOffersPicker() {
        val root = app.profiles.open()
        val sidebarUri = android.net.Uri.parse("content://test.mellownext/zen-pair-sidebar")
        val openUri = android.net.Uri.parse("content://test.mellownext/zen-pair-open")
        val provider = org.robolectric.Shadows.shadowOf(app.contentResolver)
        val snapshot =
            zenSource
                .replace("\"locked\":true", "\"name\":\"Field itinerary\",\"locked\":true")
                .replace(
                    "\"zenWorkspace\":\"trip\"",
                    "\"zenWorkspace\":\"trip\",\"userContextId\":4",
                )
        val openSnapshot =
            zenOpenTabs.replace("\"locked\":true", "\"name\":\"Field itinerary\",\"locked\":true")
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            ready(screen.get())
            val owner = screen.get().owner
            provider.registerInputStream(sidebarUri, snapshot.byteInputStream())
            provider.registerInputStream(openUri, openSnapshot.byteInputStream())
            compose.runOnIdle {
                val flow = requireNotNull(owner.partitions).root.imports
                kotlinx.coroutines.runBlocking {
                    flow.reviewDocuments(listOf(sidebarUri, openUri), app.contentResolver)
                }
            }
            compose.onNodeWithText("Field itinerary", substring = true).assertDoesNotExist()
            compose.onNodeWithText("Field Ledger", substring = true).assertDoesNotExist()
            compose.onNodeWithText("Add open tabs…").assertDoesNotExist()
            compose.onNodeWithText("Review in a protected Space…").performScrollTo().performClick()
            compose.onNodeWithText("New protected Space").performClick()
            assertNull(org.robolectric.Shadows.shadowOf(screen.get()).nextStartedActivity)
            assertNull(owner.partitions?.root?.imports?.report)

            val freshSidebar = snapshot.byteInputStream()
            val freshOpen = openSnapshot.byteInputStream()
            provider.registerInputStream(sidebarUri, freshSidebar)
            provider.registerInputStream(openUri, freshOpen)
            val initialSidebar = freshSidebar.available()
            val initialOpen = freshOpen.available()
            assertTrue(initialSidebar > 0 && initialOpen > 0)

            submit(phrase)
            assertEquals(initialSidebar, freshSidebar.available())
            assertEquals(initialOpen, freshOpen.available())
            submit(phrase)

            waitFor("Locked Space 1 · Field itinerary")
            assertEquals(0, freshSidebar.available())
            assertEquals(0, freshOpen.available())
            compose.onNodeWithText("Add open tabs…").assertDoesNotExist()
            compose.onNodeWithText("Locked Space 1 · Field itinerary").performClick()
            waitFor("Import")
            compose.onNodeWithText("Session file · 1 new · ", substring = true).assertIsDisplayed()
            compose.onNodeWithText("Add open tabs…").assertDoesNotExist()
            assertTrue(root.sidebar().rows.isEmpty())
            compose.onNodeWithText("Import").performClick()
            waitFor("Field Ledger")

            // Protected Space must never offer Import from Zen….
            compose.onNodeWithContentDescription("Mellow Next menu").performClick()
            compose.onNodeWithText("Settings").performClick()
            compose.onNodeWithText("Import from Zen…").assertDoesNotExist()
            assertNull(org.robolectric.Shadows.shadowOf(screen.get()).nextStartedActivity)
        } finally {
            screen.pause().stop().destroy()
        }
        assertTrue(root.sidebar().rows.isEmpty())
        val id = root.protectedSpaces().single().id
        root.openProtected(root.beginProtected(), id, phrase).use { space ->
            assertEquals(
                listOf("https://private.test/", "https://vault.test/"),
                space.sidebar().rows.filter { !it.folder }.map { it.url },
            )
            space.lock()
        }
    }

    @Test
    fun incomingLinksWaitForThePasswordAndAnExplicitFolderChoice() {
        val root = app.profiles.open()
        root.createIsolated("Field notes").close()
        root.createProtected(root.beginProtected(), phrase).use { space ->
            space.perform(Action.NEW_FOLDER, space.sidebar().spaceId, "Private ideas")
            space.lock()
        }
        val id = root.protectedSpaces().single().id
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        val link = requireNotNull(webAddress("https://docs.test/report"))
        try {
            val owner = screen.get().owner
            compose.waitUntil(10000) {
                org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
                owner.partitions != null && !owner.busy
            }
            compose.runOnIdle {
                owner.welcome = false
                app.offered.offer(link)
            }
            compose.onNodeWithText("Private ideas").assertDoesNotExist()
            compose.onNodeWithText("Keep in a Space").assertIsDisplayed()
            compose.onNode(isDialog()).saveScreen("keep")
            compose.onNodeWithText("Protected Space 1").performClick()
            assertNull(org.robolectric.Shadows.shadowOf(screen.get()).nextStartedActivity)
            assertNull(app.offered.link)
            compose.onNodeWithText(link.url).assertDoesNotExist()
            compose.onNodeWithText("Private ideas").assertDoesNotExist()
            submit("a different password")
            waitFor("Couldn’t unlock this Space. Check the password and try again.")
            compose.onNodeWithText(link.url).assertDoesNotExist()
            submit(phrase)
            waitFor("Keep in this Space")
            compose.onNodeWithText(link.url).assertIsDisplayed()
            compose.onNodeWithText("Private ideas").assertIsDisplayed()
            compose.onNodeWithText("All Spaces").assertDoesNotExist()
            compose.onNodeWithText("Cancel").performClick()
            compose.onNodeWithText(link.url).assertDoesNotExist()
        } finally {
            screen.pause().stop().destroy()
        }
        root.openProtected(root.beginProtected(), id, phrase).use { space ->
            assertTrue(space.sidebar().rows.single().folder)
            space.lock()
        }
        assertTrue(root.sidebar().rows.isEmpty())
        assertTrue(root.recent().isEmpty())
    }

    private fun ready(activity: BrowserActivity) {
        val owner = activity.owner
        compose.waitUntil(10000) {
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
            owner.partitions != null && !owner.busy
        }
        compose.runOnIdle { owner.welcome = false }
        compose.waitForIdle()
    }

    @Test
    fun promptsRejectUnrelatedOffersAndDisappearOnBackground() {
        val root = app.profiles.open()
        root.createProtected(root.beginProtected(), phrase).use { it.lock() }
        val id = root.protectedSpaces().single().id
        val link = requireNotNull(webAddress("https://docs.test/report"))
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            ready(screen.get())
            val gate = screen.get().access
            val uri = android.net.Uri.parse("content://test.mellownext/journal")
            compose.runOnIdle {
                assertFalse(gate.request("unknown", link = link))
                assertFalse(gate.request(id, link = link.copy(url = "file:///test")))
                assertFalse(
                    gate.request(id, snapshots = listOf(android.net.Uri.parse("file:///snapshot")))
                )
                assertFalse(gate.request(id, snapshots = listOf(uri, uri)))
                assertFalse(
                    gate.request(
                        id,
                        snapshots =
                            listOf(
                                uri,
                                android.net.Uri.parse("content://test.mellownext/second"),
                                android.net.Uri.parse("content://test.mellownext/third"),
                            ),
                    )
                )
                assertFalse(gate.request(id, snapshots = listOf(uri), link = link))
                assertFalse(gate.request(id, title = "Another"))
                assertFalse(gate.request(null, link = link))
                assertTrue(gate.request(id, link = link))
                assertFalse(gate.request(id, snapshots = listOf(uri)))
            }
            compose.onNodeWithText("Unlock Protected Space 1").assertIsDisplayed()
            screen.pause()
            assertFalse(gate.asking)
            assertFalse(gate.reviewing)
            assertFalse(gate.request(id))
            screen.resume()
            compose.onNodeWithText("Unlock Protected Space 1").assertDoesNotExist()
            compose.onNodeWithText(link.url).assertDoesNotExist()
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun onlyAConfirmedChoiceAtCreationKeepsTheProtectedProfile() {
        val root = app.profiles.open()
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        var id: String? = null
        var store: String? = null
        try {
            activity.get().setContent {
                MellowTheme("Dusk") {
                    PasswordPrompt(
                        entry = null,
                        busy = false,
                        failure = null,
                        canKeepSites = true,
                        accept = { password, keep ->
                            root.createProtected(root.beginProtected(), password).use { child ->
                                val state = newProtectedState(child, true, keep)
                                id = child.partitionId()
                                store = state.sites?.key
                                assertTrue(state.canUseChromium)
                                assertNotEquals(root.mobileSiteId(), store)
                                state.close()
                                child.lock()
                            }
                        },
                        cancel = {},
                    )
                }
            }
            val option = compose.onNodeWithText("Keep Chromium site data after locking")
            option.assertDoesNotExist()
            submit(phrase)
            option.performScrollTo().assertIsOff().performClick()
            option.assertIsOn()
            submit("a different password")
            option.assertDoesNotExist()
            assertTrue(root.protectedSpaces().isEmpty())
            submit(phrase)
            option.performScrollTo().assertIsOff().performClick()
            compose.onRoot().saveScreen("keep-sites")
            submit(phrase)
            root.openProtected(root.beginProtected(), requireNotNull(id), phrase).use { child ->
                assertEquals(requireNotNull(store), child.androidSiteStorage(true))
                child.lock()
            }
        } finally {
            activity.pause().stop().destroy()
        }
    }

    @Test
    fun creationAndResumeRequireSeparatePasswordChecks() {
        val root = app.profiles.open()
        val secretName = "Research trips"
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            ready(screen.get())
            compose.runOnIdle { assertTrue(screen.get().access.request(null, title = secretName)) }
            val window = screen.get().window
            assertNotEquals(0, window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE)
            compose.onNodeWithText("Set password").assertIsDisplayed()
            compose.onRoot().saveScreen("protected")
            checkPrivateForm(
                screen
                    .get()
                    .findViewById<android.view.ViewGroup>(android.R.id.content)
                    .getChildAt(0)
            )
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
            compose.onNodeWithText(secretName).assertIsDisplayed()
            assertEquals("Protected Space 1", root.protectedSpaces().single().label)
            compose.onNodeWithContentDescription("New folder").performClick()
            submit("Private ideas")
            waitFor("Private ideas")
            assertTrue(root.sidebar().rows.isEmpty())
        } finally {
            screen.pause()
            assertFalse(screen.get().isFinishing)
            assertFalse(requireNotNull(screen.get().owner.partitions).secureWindow())
            screen.stop().destroy()
        }
        val id = root.protectedSpaces().single().id
        val again = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            ready(again.get())
            compose.runOnIdle { assertTrue(again.get().access.request(id)) }
            compose.onNodeWithText("Private ideas").assertDoesNotExist()
            compose.onNodeWithText("Unlock Protected Space 1").assertIsDisplayed()
            submit("not the right password")
            waitFor("Couldn’t unlock this Space. Check the password and try again.")
            submit(phrase)
            waitFor("Search or enter an address")
            compose.onNodeWithContentDescription("Show sidebar").performClick()
            compose.onNodeWithText("Private ideas").assertIsDisplayed()
            assertTrue(root.sidebar().rows.isEmpty())
            val window = requireNotNull(again.get().owner.partitions)
            val protected = window.current
            val open = window.spaces().last()
            val home = window.spaces().first()
            assertSame(protected, window.current)
            compose.onNodeWithContentDescription(home.label).performClick()
            compose.onNodeWithText("Private ideas").assertDoesNotExist()
            assertSame(window.root, window.current)
            compose.onNodeWithContentDescription(open.label).performClick()
            compose.onNodeWithText("Private ideas").assertIsDisplayed()
            assertSame(protected, window.current)
            again.get().onTopResumedActivityChanged(false)
            assertFalse(again.get().isFinishing)
            assertSame(window.root, window.current)
            assertFalse(window.secureWindow())
            assertEquals(listOf(home), window.spaces())
            compose.onNodeWithText("Private ideas").assertDoesNotExist()
        } finally {
            again.pause().stop().destroy()
        }
    }

    private fun changeDisplay(
        screen: org.robolectric.android.controller.ActivityController<out ComponentActivity>,
        check: (Boolean) -> Unit,
    ) {
        val activity = screen.get()
        fun change(update: Configuration.() -> Unit) {
            val config = Configuration(screen.get().resources.configuration).apply(update)
            screen.configurationChange(config)
            compose.waitForIdle()
            assertSame(activity, screen.get())
            val light =
                config.uiMode and Configuration.UI_MODE_NIGHT_MASK !=
                    Configuration.UI_MODE_NIGHT_YES
            check(light)
        }

        change {
            uiMode =
                (uiMode and Configuration.UI_MODE_NIGHT_MASK.inv()) or
                    Configuration.UI_MODE_NIGHT_YES
        }
        change {
            keyboard = Configuration.KEYBOARD_QWERTY
            navigation = Configuration.NAVIGATION_DPAD
        }
        change { densityDpi = 240 }
        change { fontScale = 1.25f }
        change {
            uiMode =
                (uiMode and Configuration.UI_MODE_NIGHT_MASK.inv()) or
                    Configuration.UI_MODE_NIGHT_NO
        }
    }

    @Test
    fun themeAndInputDeviceChangesKeepTheActiveWindowInPlace() {
        // Mellow Checks has its own manifest. Robolectric would otherwise invent
        // a BrowserActivity with none of the real app's configuration handlers.
        if (app.packageName == "app.mellownext.checks") {
            val checks = Robolectric.buildActivity(SiteCheckActivity::class.java).setup()
            try {
                waitFor("Run four checks")
                changeDisplay(checks) { compose.onNodeWithText("Run four checks").assertExists() }
            } finally {
                checks.pause().stop().destroy()
            }
            return
        }

        app.profiles.open()
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            val activity = screen.get()
            ready(activity)
            compose.runOnIdle { assertTrue(activity.access.request(null)) }
            submit(phrase)
            submit(phrase)
            waitFor("Search or enter an address")
            val spaces = requireNotNull(activity.owner.partitions)
            val state = spaces.current
            assertTrue(state.protectedSpace)
            val draft = compose.runOnIdle {
                val url = "https://lake.test/notes"
                val tab = state.core.openUrl("", url)
                state.observe()
                state.select(tab.id)
                requireNotNull(state.current).apply {
                    started()
                    committed(url, true)
                    finished(true)
                    userInput()
                }
            }

            changeDisplay(screen) { light ->
                val window = activity.window
                val insets = WindowCompat.getInsetsController(window, window.decorView)
                assertEquals(light, insets.isAppearanceLightStatusBars)
                assertSame(state, spaces.current)
                assertSame(draft, state.current)
                assertTrue(draft.alive && draft.edited && state.foreground)
                assertTrue(spaces.secureWindow())
                assertNotEquals(
                    0,
                    activity.window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE,
                )
            }
            activity.onTopResumedActivityChanged(false)
            assertFalse(draft.alive)
            assertSame(spaces.root, spaces.current)
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun restoredWindowDoesNotInheritAnUnlockedSession() {
        app.profiles.open()
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            ready(screen.get())
            compose.runOnIdle { assertTrue(screen.get().access.request(null)) }
            submit(phrase)
            submit(phrase)
            waitFor("Search or enter an address")
            val window = requireNotNull(screen.get().owner.partitions)
            assertTrue(window.current.protectedSpace)
            screen.recreate()
            ready(screen.get())
            assertSame(window, screen.get().owner.partitions)
            assertSame(window.root, window.current)
            assertFalse(window.secureWindow())
            assertFalse(screen.get().access.asking)
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    @Config(qualifiers = "w900dp-h880dp-mdpi")
    fun foldRecreateAndRelaunchNeverReopenProtectedOrReloadDrafts() {
        val core = app.profiles.open()
        val left = core.openUrl("", "https://fold.test/left")
        val right = core.openUrl("", "https://fold.test/right")
        core.splitTabs(left.id, right.id, false)

        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            val activity = screen.get()
            ready(activity)
            val owner = activity.owner
            val window = requireNotNull(owner.partitions)
            val root = window.root
            assertTrue(root.wide)
            val rootDraft = compose.runOnIdle {
                root.observe()
                root.select(left.id)
                requireNotNull(root.current).apply {
                    started()
                    committed(left.url, true)
                    finished(true)
                    userInput()
                }
            }
            compose.waitUntil(10000) {
                org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
                core.preferences().selectedTab == left.id
            }
            assertEquals(listOf(left.id, right.id), root.panes)

            compose.runOnIdle { owner.openIsolated(null, "Field notes") }
            compose.waitUntil(10000) {
                org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
                !owner.busy && window.current !== root
            }
            val isolated = window.current
            assertTrue(isolated.separate && !isolated.protectedSpace)

            compose.runOnIdle { assertTrue(activity.access.request(null, title = "Private notes")) }
            submit(phrase)
            submit(phrase)
            compose.waitUntil(15000) {
                org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
                window.current.protectedSpace && !activity.access.asking
            }
            val secret = window.current
            val protDraft = compose.runOnIdle {
                val url = "https://secret.test/draft"
                val tab = secret.core.openUrl("", url)
                secret.observe()
                secret.select(tab.id)
                requireNotNull(secret.current).apply {
                    started()
                    committed(url, true)
                    finished(true)
                    userInput()
                }
            }

            screen.recreate()
            ready(screen.get())
            assertSame(window, screen.get().owner.partitions)
            assertSame(root, window.current)
            assertFalse(window.secureWindow())
            assertFalse(screen.get().access.asking)
            assertFalse(protDraft.alive)
            assertEquals(
                listOf(SpaceKind.ORDINARY, SpaceKind.ISOLATED),
                window.spaces().map { it.kind },
            )
            assertTrue(root.wide)
            assertEquals(left.id, root.selected)
            assertEquals(listOf(left.id, right.id), root.panes)
            assertTrue(rootDraft.alive && rootDraft.edited)
        } finally {
            screen.pause().stop().destroy()
        }

        val again = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            ready(again.get())
            val reopened = requireNotNull(again.get().owner.partitions)
            assertSame(reopened.root, reopened.current)
            assertFalse(reopened.secureWindow())
            assertEquals(listOf(SpaceKind.ORDINARY), reopened.spaces().map { it.kind })
            assertTrue(reopened.root.wide)
            assertEquals(left.id, reopened.root.selected)
            assertEquals(listOf(left.id, right.id), reopened.root.panes)
            assertTrue(reopened.root.tabs.isEmpty())
            assertTrue(reopened.root.recovered.isEmpty())
            compose.onAllNodesWithText("Open page").assertCountEquals(2)
        } finally {
            again.pause().stop().destroy()
        }
    }
}
