package app.mellownext.lab

import android.content.Intent
import android.view.WindowManager
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import app.mellownext.core.Action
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
        val launch: Intent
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
                    flow.reviewDocument(document, app.contentResolver)
                }
            }
            compose.onNodeWithText("Field itinerary", substring = true).assertDoesNotExist()
            compose.onNodeWithText("Review in a protected Space…").performScrollTo().performClick()
            compose.onNodeWithText("New protected Space").performClick()
            launch = org.robolectric.Shadows.shadowOf(screen.get()).nextStartedActivity
            assertEquals(ProtectedActivity::class.java.name, launch.component?.className)
            assertNull(launch.data)
            assertEquals(setOf(ProtectedActivity.REVIEW), launch.extras?.keySet())
            assertFalse(launch.getStringExtra(ProtectedActivity.REVIEW)!!.contains("content:"))
            assertNull(owner.partitions?.root?.imports?.report)
        } finally {
            screen.pause().stop().destroy()
        }
        val fresh = snapshot.byteInputStream()
        provider.registerInputStream(document, fresh)
        val child = Robolectric.buildActivity(ProtectedActivity::class.java, launch).setup()
        try {
            val initial = fresh.available()
            assertTrue(initial > 0)
            submit(phrase)
            assertEquals(initial, fresh.available())
            compose.onNodeWithText("Field itinerary", substring = true).assertDoesNotExist()
            submit(phrase)
            waitFor("Container 4")
            assertEquals(0, fresh.available())
            compose.onRoot().saveScreen("zen-choices")
            compose.onNodeWithText("Locked Space 1 · Field itinerary").performClick()
            waitFor("Import")
            assertTrue(root.sidebar().rows.isEmpty())
            compose.onNodeWithText("Import").performClick()
            waitFor("Field itinerary")
        } finally {
            child.pause().stop().destroy()
        }
        val stale = Robolectric.buildActivity(ProtectedActivity::class.java, launch).create()
        assertTrue(stale.get().isFinishing)
        stale.destroy()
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
    fun incomingLinksWaitForThePasswordAndAnExplicitFolderChoice() {
        val root = app.profiles.open()
        root.createIsolated("Field notes").close()
        root.createProtected(root.beginProtected(), phrase).use { space ->
            space.perform(Action.NEW_FOLDER, space.sidebar().spaceId, "Private ideas")
            space.lock()
        }
        val id = root.protectedSpaces().single().id
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        val launch: Intent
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
            launch = org.robolectric.Shadows.shadowOf(screen.get()).nextStartedActivity
            assertEquals(ProtectedActivity::class.java.name, launch.component?.className)
            assertNull(launch.data)
            assertNull(launch.clipData)
            assertEquals(
                setOf(ProtectedActivity.SPACE, ProtectedActivity.KEEP),
                launch.extras?.keySet(),
            )
            assertEquals(id, launch.getStringExtra(ProtectedActivity.SPACE))
            java.util.UUID.fromString(launch.getStringExtra(ProtectedActivity.KEEP))
            assertNull(app.offered.link)
        } finally {
            screen.pause().stop().destroy()
        }
        val child = Robolectric.buildActivity(ProtectedActivity::class.java, launch).setup()
        try {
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
            child.pause().stop().destroy()
        }
        val stale = Robolectric.buildActivity(ProtectedActivity::class.java, launch).create()
        assertTrue(stale.get().isFinishing)
        stale.destroy()
        root.openProtected(root.beginProtected(), id, phrase).use { space ->
            assertTrue(space.sidebar().rows.single().folder)
            space.lock()
        }
        assertTrue(root.sidebar().rows.isEmpty())
        assertTrue(root.recent().isEmpty())
    }

    @Test
    fun incomingAddressStaysBoundToOneSpaceAndOutOfImportReviews() {
        val root = app.profiles.open()
        root.createProtected(root.beginProtected(), phrase).use { it.lock() }
        val id = root.protectedSpaces().single().id
        val link = requireNotNull(webAddress("https://docs.test/report"))
        val profiles = app.profiles
        assertNull(profiles.offerKeep(root, "unknown", link))
        assertNull(profiles.offerKeep(root, id, link.copy(url = "file:///test")))
        val key = requireNotNull(profiles.offerKeep(root, id, link))
        assertNull(profiles.takeZen(root, id, key))
        assertNull(profiles.takeKeep(root, "second", key))
        assertNull(profiles.takeKeep(root, id, "different"))
        assertEquals(link, profiles.takeKeep(root, id, key))
        assertNull(profiles.takeKeep(root, id, key))
        val next = requireNotNull(profiles.offerKeep(root, id, link))
        org.robolectric.shadows.ShadowSystemClock.advanceBy(java.time.Duration.ofSeconds(31))
        assertNull(profiles.takeKeep(root, id, next))
    }

    @Test
    fun reviewIntentIsBoundToOneDestinationAndSession() {
        val root = app.profiles.open()
        val uri = android.net.Uri.parse("content://test.mellownext/journal")
        assertNull(app.profiles.offerZen(root, "first", android.net.Uri.parse("file:///snapshot")))
        val key = requireNotNull(app.profiles.offerZen(root, "first", uri))
        assertNull(app.profiles.takeZen(root, null, key))
        assertNull(app.profiles.takeZen(root, "second", key))
        assertNull(app.profiles.takeZen(root, "first", "different"))
        assertEquals(uri, app.profiles.takeZen(root, "first", key))
        assertNull(app.profiles.takeZen(root, "first", key))
        val next = requireNotNull(app.profiles.offerZen(root, null, uri))
        org.robolectric.shadows.ShadowSystemClock.advanceBy(java.time.Duration.ofSeconds(31))
        assertNull(app.profiles.takeZen(root, null, next))
    }

    @Test
    fun creationAndResumeRequireSeparatePasswordChecks() {
        val root = app.profiles.open()
        val secretName = "Research trips"
        val token = requireNotNull(app.profiles.offerTitle(root, secretName))
        val intent =
            Intent(app, ProtectedActivity::class.java).putExtra(ProtectedActivity.NAME, token)
        val screen = Robolectric.buildActivity(ProtectedActivity::class.java, intent).setup()
        try {
            assertNull(app.profiles.takeTitle(root, token))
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
