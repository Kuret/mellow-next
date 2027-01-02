package app.mellownext.lab

import android.content.Context
import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.foundation.layout.requiredWidth
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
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
        sealed: Boolean = false,
        factory: (MobileTab) -> NativePage = { error("Unexpected load") },
        viewport: () -> Modifier = { Modifier },
        test: BrowserState.() -> Unit,
    ) {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val directory = folder.newFolder().path
        val session =
            if (sealed) Session.openBrowser(directory, testStore()) else Session.open(directory, null)
        session.use { core ->
            val state = core.collection()
            try {
                state.home()
                state.preferences { it.copy(appearance = theme, rightSide = right) }
                runBlocking { state.drain() }
                val actions = MobileActions(factory = factory)
                activity.get().setContent {
                    MellowTheme(state.prefs.appearance) {
                        MobileWindow(state, actions, viewport().fillMaxSize())
                    }
                }
                state.test()
            } finally {
                activity.pause().stop().destroy()
                state.close()
            }
        }
    }

    private class Surface(private val tab: MobileTab? = null, private val form: Boolean? = null) :
        NativePage {
        var attached = 0
        var releases = 0
        var closed = false
        override val canMute = true
        var muted = false

        override fun muteOutput(muted: Boolean) {
            this.muted = muted
        }

        override fun attach(context: Context): View =
            View(context).also {
                attached++
                if (form != null) {
                    val manager =
                        context.getSystemService(android.view.autofill.AutofillManager::class.java)
                    org.robolectric.Shadows.shadowOf(manager).setEnabled(form)
                    tab?.access?.attach(it) { true }
                }
            }

        override fun release(view: View) {
            releases++
            tab?.access?.detach(view)
            tab?.lifecycle(false, false)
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

    /** The Files app. Opening the chosen document is what creates it on disk. */
    @Test
    fun aPickerGrantSavesNothingAfterAPeerClosesTheTab() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = screen.get()
        val app = activity.applicationContext
        val shadow = org.robolectric.Shadows.shadowOf(activity)
        val saved = java.io.File(folder.newFolder(), "Weather notes.txt")
        val grant = android.content.Intent().setData(documentDestination(app, saved, "text/plain"))
        assertTrue(android.provider.DocumentsContract.isDocumentUri(app, grant.data))
        Session.open(folder.newFolder().path, null).use { core ->
            val source = core.openUrl("", "https://water.example")
            val other = core.openUrl("", "https://lake.test")
            val state = BrowserState(core)
            val weather = "mountain weather observations".byteInputStream()
            val trail = "A lake in the mountains".byteInputStream()
            fun offer(name: String, body: java.io.InputStream) =
                state.downloads.offer(
                    state.current!!,
                    org.mozilla.geckoview.WebResponse.Builder("https://files.test/map")
                        .statusCode(200)
                        .header("Content-Disposition", "attachment; filename=\"$name\"")
                        .header("Content-Length", body.available().toString())
                        .body(body)
                        .build(),
                )
            try {
                state.select(source.id)
                runBlocking { state.drain() }
                val actions = MobileActions(factory = { Surface() })
                activity.setContent {
                    MellowTheme("Dusk") { MobileWindow(state, actions, Modifier.fillMaxSize()) }
                }
                compose.waitForIdle()
                compose.runOnIdle { offer("Weather notes.txt", weather) }
                compose.onNodeWithText("Choose location…").performClick()
                val intent = shadow.nextStartedActivityForResult.intent
                // The system picker covers the app, as BrowserActivity.onPause reports it.
                val file = compose.runOnIdle {
                    requireNotNull(state.downloads.active).also {
                        assertEquals(SavePhase.Choosing, it.phase)
                        state.foreground = false
                        it.page.lifecycle(false, false)
                    }
                }
                compose.waitForIdle()
                // A second device closes the tab. Android then delivers the
                // picker result and resumes the activity in one main-thread turn.
                compose.runOnIdle {
                    core.closeTab(source.id)
                    shadow.receiveResult(intent, android.app.Activity.RESULT_OK, grant)
                    state.foreground = true
                }
                compose.waitForIdle()
                compose
                    .onNodeWithText("The tab closed or changed before the file was saved.")
                    .assertIsDisplayed()
                compose.onNodeWithText("Weather notes.txt").assertDoesNotExist()
                assertNull(state.downloads.active)
                assertFalse(file.page.alive)
                assertNull(core.currentVisit(source.id))
                assertEquals(29, weather.available())
                assertFalse(saved.exists())

                // The next file starts its own review on a surviving tab.
                compose.runOnIdle { state.select(other.id) }
                compose.waitForIdle()
                compose.runOnIdle { offer("Trail notes.txt", trail) }
                compose.onNodeWithText("Trail notes.txt").assertIsDisplayed()
                // A repeated delivery of the old grant has no authority over it.
                compose.runOnIdle {
                    shadow.receiveResult(intent, android.app.Activity.RESULT_OK, grant)
                }
                compose.waitForIdle()
                compose.onNodeWithText("Choose location…").assertIsEnabled()
                assertEquals(SavePhase.Review, state.downloads.active?.phase)
                assertNull(shadow.nextStartedActivityForResult)
                assertEquals(23, trail.available())
                assertFalse(saved.exists())

                // Control: the grant was usable all along.
                app.contentResolver.openFileDescriptor(grant.data!!, "rw")!!.close()
                assertTrue(saved.exists())
            } finally {
                screen.pause().stop().destroy()
                state.close()
            }
        }
    }

    @Test
    fun aPickerGrantSavesNothingAfterChangingSpaceAndAllowsASubsequentSave() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = screen.get()
        val app = activity.applicationContext
        val shadow = org.robolectric.Shadows.shadowOf(activity)
        val firstSaved = java.io.File(folder.newFolder(), "Private notes.txt")
        val firstGrant =
            android.content.Intent().setData(documentDestination(app, firstSaved, "text/plain"))
        assertTrue(android.provider.DocumentsContract.isDocumentUri(app, firstGrant.data))
        Session.open(folder.newFolder().path, null).use { core ->
            val source = core.openUrl("", "https://water.example")
            val otherSpace = core.createSpace("Reading")
            val otherTab = core.openUrl(otherSpace, "https://lake.test")
            val state = BrowserState(core, io = kotlinx.coroutines.Dispatchers.Unconfined)
            val weather = "mountain weather observations".byteInputStream()
            val weatherSize = weather.available()
            val hidden = "private hidden observations".byteInputStream()
            val hiddenSize = hidden.available()
            val fresh = "Fresh lake notes".byteInputStream()
            val freshSize = fresh.available()
            fun offer(
                name: String,
                body: java.io.InputStream,
                url: String = "https://files.test/map?secret=redacted",
            ) =
                state.downloads.offer(
                    state.current!!,
                    org.mozilla.geckoview.WebResponse.Builder(url)
                        .statusCode(200)
                        .header("Content-Disposition", "attachment; filename=\"$name\"")
                        .header("Content-Length", body.available().toString())
                        .body(body)
                        .build(),
                )
            fun choose(): android.content.Intent {
                compose.onNodeWithText("Choose location…").performClick()
                return shadow.nextStartedActivityForResult.intent.also { intent ->
                    assertEquals(android.content.Intent.ACTION_CREATE_DOCUMENT, intent.action)
                    compose.runOnIdle {
                        val file = requireNotNull(state.downloads.active)
                        assertEquals(SavePhase.Choosing, file.phase)
                        state.foreground = false
                        file.page.lifecycle(false, false)
                    }
                    compose.waitForIdle()
                }
            }
            try {
                state.select(source.id)
                runBlocking { state.drain() }
                val actions = MobileActions(factory = { Surface() })
                activity.setContent {
                    MellowTheme("Dusk") { MobileWindow(state, actions, Modifier.fillMaxSize()) }
                }
                compose.waitForIdle()

                // Changing an ordinary Space during ACTION_CREATE_DOCUMENT rejects the late grant
                // without writing or deleting, and leaks no filename or URL details.
                compose.runOnIdle { offer("Private notes.txt", weather) }
                val firstIntent = choose()
                compose.runOnIdle {
                    state.changeSpace(otherSpace)
                    shadow.receiveResult(firstIntent, android.app.Activity.RESULT_OK, firstGrant)
                    state.foreground = true
                }
                compose.waitForIdle()
                compose
                    .onNodeWithText("The tab closed or changed before the file was saved.")
                    .assertIsDisplayed()
                compose.onNodeWithText("Private notes.txt", substring = true).assertDoesNotExist()
                compose.onNodeWithText("files.test", substring = true).assertDoesNotExist()
                compose.onNodeWithText("secret=redacted", substring = true).assertDoesNotExist()
                assertEquals(otherSpace, state.side.spaceId)
                assertEquals(
                    "The tab closed or changed before the file was saved.",
                    state.message,
                )
                assertNull(state.downloads.active)
                assertEquals(source, core.currentVisit(source.id))
                assertEquals(weatherSize, weather.available())
                assertFalse(firstSaved.exists())

                // Hiding the session before the Compose callback runs rejects the late grant
                // without writing, deleting, or leaving any notice behind.
                compose.runOnIdle { state.select(otherTab.id) }
                compose.waitForIdle()
                compose.runOnIdle { offer("Hidden notes.txt", hidden) }
                val hiddenIntent = choose()
                compose.runOnIdle {
                    core.lock()
                    shadow.receiveResult(hiddenIntent, android.app.Activity.RESULT_OK, firstGrant)
                    state.foreground = true
                }
                compose.waitForIdle()
                assertTrue(state.side.locked)
                assertNull(state.downloads.active)
                assertNull(state.message)
                compose
                    .onNodeWithText("The tab closed or changed before the file was saved.")
                    .assertDoesNotExist()
                compose.onNodeWithText("Hidden notes.txt", substring = true).assertDoesNotExist()
                compose.onNodeWithText("secret=redacted", substring = true).assertDoesNotExist()
                assertEquals(hiddenSize, hidden.available())
                assertFalse(firstSaved.exists())

                // Reopening the Space leaves no stale notice; a late old grant cannot hijack a
                // fresh offer, and a fresh grant saves only the new file.
                compose.runOnIdle {
                    core.unlock()
                    state.observe()
                    state.changeSpace(otherSpace)
                    state.select(otherTab.id)
                }
                compose.waitForIdle()
                assertFalse(state.side.locked)
                assertNull(state.message)
                compose.runOnIdle { offer("Lake notes.txt", fresh, "https://files.test/lake") }
                compose.onNodeWithText("Lake notes.txt").assertIsDisplayed()
                compose.runOnIdle {
                    shadow.receiveResult(firstIntent, android.app.Activity.RESULT_OK, firstGrant)
                }
                compose.waitForIdle()
                assertEquals(SavePhase.Review, state.downloads.active?.phase)
                assertNull(shadow.nextStartedActivityForResult)
                assertEquals(freshSize, fresh.available())
                assertFalse(firstSaved.exists())

                val freshSaved = java.io.File(folder.newFolder(), "Lake notes.txt")
                val freshGrant =
                    android.content
                        .Intent()
                        .setData(documentDestination(app, freshSaved, "text/plain"))
                assertTrue(android.provider.DocumentsContract.isDocumentUri(app, freshGrant.data))
                val freshIntent = choose()
                compose.runOnIdle {
                    shadow.receiveResult(freshIntent, android.app.Activity.RESULT_OK, freshGrant)
                    state.foreground = true
                }
                compose.waitForIdle()
                compose.onNodeWithText("Download saved.").assertIsDisplayed()
                assertNull(state.downloads.active)
                assertEquals("Fresh lake notes", freshSaved.readText())
                assertFalse(firstSaved.exists())
            } finally {
                screen.pause().stop().destroy()
                state.close()
            }
        }
    }

    @Test
    fun ctrlWDoesNotCloseTabBehindPagePrompts() =
        window(factory = { Surface() }) {
            compose.runOnIdle {
                open("https://lake.test/path")
                runBlocking { drain() }
            }
            compose.runOnIdle {
                val page = current!!
                page.committed(page.url, true)
                page.finished(true)
                runBlocking { drain() }
                val id = selected
                val ctrlW =
                    android.view.KeyEvent(
                        1L,
                        3L,
                        android.view.KeyEvent.ACTION_DOWN,
                        android.view.KeyEvent.KEYCODE_W,
                        0,
                        android.view.KeyEvent.META_CTRL_ON,
                    )
                fun stillOpen() {
                    assertTrue(shortcut(ctrlW))
                    runBlocking { drain() }
                    assertEquals(id, selected)
                    assertNotNull(core.currentVisit(id))
                }

                assertNotNull(page.questions.offer(QuestionKind.Confirm, page.url, "Continue?") {})
                stillOpen()
                assertNotNull(page.questions.current)
                page.questions.cancel()

                assertTrue(page.links.offer("https://other.test/"))
                stillOpen()
                assertNotNull(page.links.current)
                assertTrue(back())
                assertNull(page.links.current)

                page.uploads.userGesture()
                assertNotNull(page.uploads.offer(false) {})
                stillOpen()
                assertNotNull(page.uploads.current)
                page.uploads.cancel()

                val response =
                    org.mozilla.geckoview.WebResponse.Builder("https://lake.test/file.txt")
                        .statusCode(200)
                        .body("file".byteInputStream())
                        .build()
                downloads.offer(page, response)
                assertEquals(SavePhase.Review, downloads.active?.phase)
                stillOpen()
                assertNotNull(downloads.active)
                downloads.cancel()

                choosingLink = true
                stillOpen()
                choosingLink = false

                show(Card.Settings)
                assertTrue(shortcut(ctrlW))
                assertNull(sheet)
                assertEquals(id, selected)
                assertTrue(shortcut(ctrlW))
                runBlocking { drain() }
                assertNull(core.currentVisit(id))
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
    fun aLongPressOffersLinkActionsOnTheCurrentPageOnly() =
        window(factory = { Surface(it) }) {
            val link = "https://developer.mozilla.org/en-US/docs/Web/API/URL?tab=overview#examples"
            compose.runOnIdle {
                open("https://example.test/guide")
                runBlocking { drain() }
            }
            val source = compose.runOnIdle {
                val tab = current!!
                tab.committed(tab.url, true)
                tab.finished(true)
                runBlocking { drain() }
                assertTrue(tab.links.offer(link))
                tab
            }
            compose.onNodeWithText("https://developer.mozilla.org").assertIsDisplayed()
            compose
                .onNodeWithText("/en-US/docs/Web/API/URL?tab=overview#examples")
                .assertIsDisplayed()
            compose.onNode(isDialog()).saveScreen("link-menu")
            compose.onNodeWithText("Copy link").performClick()
            compose.runOnIdle {
                val clipboard = org.robolectric.RuntimeEnvironment.getApplication().clipboard()
                val saved = checkNotNull(clipboard.primaryClip)
                assertEquals(link, saved.getItemAt(0).text)
                assertTrue(
                    saved.description.extras!!.getBoolean(
                        android.content.ClipDescription.EXTRA_IS_SENSITIVE
                    )
                )
                clipboard.clearPrimaryClip()
                assertTrue(source.links.offer(link))
            }
            compose.onNodeWithText("Open in background").performClick()
            compose.runOnIdle {
                runBlocking { drain() }
                assertSame(current, source)
                val child = side.rows.single { it.url == link }
                assertNull(tabs[child.id])
                assertTrue(source.links.offer(link))
            }
            compose.onNodeWithText("Open link in Gecko").assertIsDisplayed()
            compose.runOnIdle { source.started() }
            compose.onNodeWithText("Open link in Gecko").assertDoesNotExist()
        }

    @Test
    fun deviceConsentCanStopABackgroundPageWithoutRemovingItsSharedTab() =
        window(theme = "Dusk", factory = { Surface(it, form = false) }) {
            val granted = mutableListOf<Boolean>()
            val permissions = DeviceInput.Both.permissions.toTypedArray()
            val app =
                org.robolectric.Shadows.shadowOf(
                    org.robolectric.RuntimeEnvironment.getApplication()
                )
            app.grantPermissions(*permissions)
            try {
                compose.runOnIdle {
                    open("https://lake.test:8443/path?private")
                    runBlocking { drain() }
                }
                val tab = compose.runOnIdle {
                    current!!.also {
                        it.committed(it.url, true)
                        it.finished(true)
                        show(Card.Shield)
                    }
                }
                fun ask() {
                    compose.onNodeWithText("Camera and microphone…").performClick()
                    compose.onNodeWithText("Review both").performScrollTo().performClick()
                    compose.onRoot().saveScreen("waiting-capture")
                    compose.onNodeWithText("Waiting for the site · Cancel").assertIsDisplayed()
                    compose.runOnIdle {
                        media.gesture(tab)
                        assertTrue(
                            media.offer(tab, tab.url, DeviceInput.Both, Any()) { granted += it }
                        )
                    }
                    compose
                        .onNodeWithText("Allow camera and microphone access?")
                        .assertIsDisplayed()
                    compose.onNodeWithText("https://lake.test:8443").assertIsDisplayed()
                    compose.onNodeWithText("?private", substring = true).assertDoesNotExist()
                }
                ask()
                compose.onNodeWithText("Block").performClick()
                compose.runOnIdle {
                    assertEquals(listOf(false), granted)
                    assertNull(media.grant)
                    show(Card.Shield)
                }
                ask()
                compose.mainClock.advanceTimeBy(500)
                compose.onNode(isDialog()).saveScreen("camera")
                compose.onNodeWithText("Allow for this tab").performClick()
                compose.runOnIdle {
                    assertEquals(listOf(false, true), granted)
                    open("https://ridge.test/")
                    runBlocking { drain() }
                }
                compose.onNodeWithText("Camera and microphone allowed").assertIsDisplayed()
                compose.onRoot().saveScreen("device-access")
                compose.onNodeWithText("Camera and microphone allowed").performClick()
                compose.mainClock.advanceTimeBy(500)
                compose.onNodeWithText("Stop and unload page").performClick()
                compose.runOnIdle {
                    assertFalse(tab.alive)
                    assertNull(media.grant)
                    assertNotNull(side.item(tab.id))
                    assertTrue(current!!.alive)
                    assertEquals("https://ridge.test/", current!!.url)
                }
            } finally {
                app.denyPermissions(*permissions)
            }
        }

    @Test fun androidDevicePermissionDenialEndsTheAttempt() = androidDevicePermission(allow = false)

    @Test
    fun androidDevicePermissionCannotFollowANewDocumentAtTheSameAddress() =
        androidDevicePermission(allow = true, reload = true)

    @Test fun androidDevicePermissionNeverGrantsSiteAccess() = androidDevicePermission(allow = true)

    private fun androidDevicePermission(allow: Boolean, reload: Boolean = false) {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = screen.get()
        val shadow = org.robolectric.Shadows.shadowOf(activity)
        val app =
            org.robolectric.Shadows.shadowOf(org.robolectric.RuntimeEnvironment.getApplication())
        val mic = android.Manifest.permission.RECORD_AUDIO
        val camera = android.Manifest.permission.CAMERA
        app.grantPermissions(camera) // May already be allowed for QR scanning.
        app.denyPermissions(mic)
        Session.open(folder.newFolder().path, null).use { core ->
            val start = core.openUrl("", "https://lake.test/meeting")
            val state = BrowserState(core)
            try {
                state.select(start.id)
                runBlocking { state.drain() }
                val actions = MobileActions(factory = { Surface(it, form = false) })
                activity.setContent {
                    MellowTheme("Dusk") { MobileWindow(state, actions, Modifier.fillMaxSize()) }
                }
                val tab = compose.runOnIdle {
                    checkNotNull(state.current).also {
                        it.committed(start.url, true)
                        it.finished(true)
                        state.show(Card.Shield)
                    }
                }
                fun answer() {
                    compose.onNodeWithText("Review both").performScrollTo().performClick()
                    compose.runOnIdle {
                        val request = checkNotNull(shadow.lastRequestedPermission)
                        assertArrayEquals(arrayOf(mic), request.requestedPermissions)
                        assertNull(state.media.listening)
                        state.foreground = false
                        tab.lifecycle(false, false)
                        if (reload) {
                            tab.started()
                            tab.committed(start.url, true)
                            tab.finished(true)
                        }
                        if (allow) app.grantPermissions(mic)
                        @Suppress("DEPRECATION")
                        activity.onRequestPermissionsResult(
                            request.requestCode,
                            request.requestedPermissions,
                            intArrayOf(
                                if (allow) android.content.pm.PackageManager.PERMISSION_GRANTED
                                else android.content.pm.PackageManager.PERMISSION_DENIED
                            ),
                        )
                    }
                    compose.runOnIdle {
                        assertNull(state.media.listening)
                        state.foreground = true
                    }
                    compose.waitForIdle()
                    assertNull(state.media.grant)
                    assertNull(state.media.request)
                }
                assertNull(shadow.lastRequestedPermission)
                compose.onNodeWithText("Camera and microphone…").performClick()
                answer()
                if (allow && !reload) {
                    compose.onNodeWithText("Waiting for the site · Cancel").performClick()
                }
                compose.runOnIdle {
                    assertNull(state.media.listening)
                    state.media.gesture(tab)
                    assertFalse(
                        state.media.offer(tab, start.url, DeviceInput.Both, Any()) { fail() }
                    )
                }
            } finally {
                screen.pause().stop().destroy()
                state.close()
                app.denyPermissions(camera, mic)
            }
        }
    }

    @Test
    fun deviceAutofillSwitchRevokesConsentWithoutApprovingAnyPage() =
        window(sealed = true, factory = { Surface(it, form = true) }) {
            compose.runOnIdle {
                open("https://lake.test")
                runBlocking { drain() }
            }
            val tab = compose.runOnIdle {
                val tab = current!!
                tab.committed(tab.url, true)
                tab.finished(true)
                assertTrue(tab.forms.approve(requireNotNull(tab.forms.offer)))
                show(Card.Settings)
                tab
            }
            fun toggle() {
                compose
                    .onNodeWithText("Offer Android Autofill on this device")
                    .performScrollTo()
                    .performClick()
                compose.runOnIdle {
                    runBlocking { drain() }
                    show(Card.Shield)
                }
            }
            toggle()
            compose.onNodeWithText("Android Autofill…").assertDoesNotExist()
            compose
                .onNodeWithText("Android Autofill is off on this device.", substring = true)
                .assertExists()
            compose.runOnIdle {
                assertFalse(tab.forms.approved)
                assertNull(tab.forms.offer)
                show(Card.Settings)
            }
            toggle()
            compose.onNodeWithText("Android Autofill…").assertExists()
            compose.onNodeWithText("Allow Autofill for this page").assertDoesNotExist()
            compose.runOnIdle { assertFalse(tab.forms.approved) }
        }

    @Test
    fun autofillNeedsAnEnabledService() =
        window(sealed = true, factory = { Surface(it, form = false) }) {
            compose.runOnIdle {
                open("https://lake.test")
                runBlocking { drain() }
            }
            compose.runOnIdle {
                val tab = current!!
                tab.committed(tab.url, true)
                tab.finished(true)
                show(Card.Shield)
            }
            compose.onNodeWithText("Android Autofill…").performClick()
            compose
                .onNodeWithText("Choose an Autofill service", substring = true)
                .assertIsDisplayed()
            compose.onNodeWithText("Allow Autofill for this page").assertDoesNotExist()
            compose.onNodeWithText("Cancel").performClick()
            compose.runOnIdle {
                assertFalse(current!!.forms.approved)
                current!!.started()
                current!!.committed("http://lake.test/", true)
                current!!.finished(true)
            }
            compose.onNodeWithText("Unencrypted HTTP").assertIsDisplayed()
            compose.onNodeWithText("Android Autofill…").assertDoesNotExist()
        }

    @Test
    fun autofillReviewExpiresOnNavigationAndNeverPersistsAnApproval() =
        window(sealed = true, factory = { Surface(it, form = true) }) {
            compose.runOnIdle {
                open("https://lake.test:8443/path?private")
                runBlocking { drain() }
            }
            val tab = compose.runOnIdle {
                val tab = current!!
                tab.committed(tab.url, true)
                tab.finished(true)
                show(Card.Shield)
                tab
            }
            compose.onNodeWithText("Android Autofill…").performClick()
            compose.onNodeWithText("https://lake.test:8443").assertIsDisplayed()
            compose.onNodeWithText("Allow Autofill for this page").assertExists()
            compose.onRoot().saveScreen("autofill")
            compose.runOnIdle {
                assertFalse(tab.forms.approved)
                tab.started()
                tab.committed("https://ridge.test/", true)
                tab.finished(true)
            }
            compose.onNodeWithText("Allow Autofill for this page").assertDoesNotExist()
            compose.onNodeWithText("Android Autofill…").performClick()
            compose.onNodeWithText("https://ridge.test").assertIsDisplayed()
            compose.onNodeWithText("Allow Autofill for this page").performScrollTo().performClick()
            compose.runOnIdle {
                assertNull(sheet)
                assertFalse(revealing)
                assertTrue(tab.forms.approved)
                show(Card.Shield)
            }
            compose.onNodeWithText("Turn off Autofill").performClick()
            compose.onNodeWithText("Android Autofill…").performClick()
            compose.onNodeWithText("Allow Autofill for this page").performScrollTo().performClick()
            compose.runOnIdle {
                assertTrue(tab.forms.approved)
                park()
                assertFalse(tab.forms.approved)
            }
        }

    @Test
    @Config(qualifiers = "w900dp-h880dp-mdpi")
    fun focusingTheOtherVisiblePaneTurnsAutofillOff() =
        window(sealed = true, factory = { Surface(it, form = true) }) {
            val left = side.rows.single { it.title == "The Rust Programming Language" }.id
            val right = side.rows.single { it.title == "MDN Web Docs" }.id
            compose.runOnIdle { select(left) }
            val (tab, offer) =
                compose.runOnIdle {
                    assertEquals(listOf(left, right), panes)
                    val tab = checkNotNull(current)
                    assertEquals(Engine.Chromium, tab.engine)
                    tab.committed(tab.url, true)
                    tab.finished(true)
                    val offer = checkNotNull(tab.forms.offer)
                    assertTrue(tab.forms.approve(offer))
                    tab to offer
                }
            compose.runOnIdle {
                assertTrue(tab.forms.approved)
                focus(right)
            }
            compose.runOnIdle {
                assertTrue(tab.visible)
                assertFalse(tab.forms.approved)
                assertNull(tab.forms.offer)
                focus(left)
            }
            compose.runOnIdle {
                // The same document is still loaded. Only the focus change ended approval.
                assertSame(offer, tab.forms.offer)
                assertFalse(tab.forms.approved)
            }
        }

    @Test
    fun soundFollowsTheLocalTabAcrossVisiblePanesAndRendererChanges() =
        window(factory = { Surface(it) }) {
            compose.runOnIdle {
                action(Action.GLOBAL_ENGINE, "", "Gecko")
                runBlocking { drain() }
                open("https://lake.test:8443/path?private")
                runBlocking { drain() }
            }
            val first = compose.runOnIdle {
                val tab = current!!
                tab.committed(tab.url, true)
                tab.finished(true)
                show(Card.Shield)
                tab.driver as Surface
            }
            compose.onNodeWithText("https://lake.test:8443").assertIsDisplayed()
            compose.onNodeWithText("Copy origin").assertIsDisplayed()
            compose.onRoot().saveScreen("protections")
            compose.onNodeWithText("Mute tab").performClick()
            val id = compose.runOnIdle {
                assertTrue(first.muted)
                val firstId = selected
                open("https://ridge.test/")
                runBlocking { drain() }
                firstId
            }
            val second = compose.runOnIdle {
                assertTrue(first.muted)
                val currentSurface = current!!.driver as Surface
                assertFalse(currentSurface.muted)
                select(id)
                currentSurface
            }
            compose.runOnIdle {
                assertTrue(first.muted)
                assertTrue(second.muted)
                action(Action.TAB_ENGINE, id, "Chromium")
                runBlocking { drain() }
            }
            compose.onNodeWithText("Opening in Chromium…").assertIsDisplayed()
            compose.runOnIdle {
                val candidate = requireNotNull(replacement)
                assertTrue(candidate.muted)
                candidate.committed(candidate.url, true)
                candidate.finished(true)
            }
            compose.runOnIdle { runBlocking { drain() } }
            compose.runOnIdle {
                assertEquals(Engine.Chromium, current!!.engine)
                assertTrue((current!!.driver as Surface).muted)
                show(Card.Shield)
            }
            compose.onNodeWithText("checks only the first address", substring = true).assertExists()
            compose.onNodeWithText("Unmute tab").performClick()
            compose.runOnIdle {
                assertFalse((current!!.driver as Surface).muted)
                assertTrue(second.muted)
            }
        }

    @Test
    @Config(qualifiers = "w320dp-h720dp-mdpi")
    fun aChangedDefaultDoesNotMislabelTheLiveEngine() =
        window(factory = { Surface() }) {
            val label = "GeckoView " + org.mozilla.geckoview.BuildConfig.MOZ_APP_VERSION
            compose.runOnIdle {
                action(Action.GLOBAL_ENGINE, "", "Gecko")
                runBlocking { drain() }
                open("https://lake.test")
                runBlocking { drain() }
            }
            val live = compose.runOnIdle {
                val tab = requireNotNull(current)
                tab.started()
                tab.committed(tab.url, true)
                tab.finished(true)
                action(Action.GLOBAL_ENGINE, "", "Chromium")
                runBlocking { drain() }
                show(Card.TabEngine)
                tab
            }
            compose.onNodeWithText("Using $label\nOn reload · Chromium").assertIsDisplayed()
            compose.onRoot().saveScreen("engine-next")
            compose.runOnIdle {
                action(Action.GLOBAL_ENGINE, "", "WebKit")
                runBlocking { drain() }
                show(Card.TabEngine)
            }
            compose.onNodeWithText("Using $label\nRequested engine · WebKit").assertIsDisplayed()
            compose.runOnIdle { show(Card.Shield) }
            compose.onNodeWithText(label).assertIsDisplayed()
            compose.onNodeWithText("checks only the first address", substring = true).assertDoesNotExist()
            compose.onNodeWithText("Tab engine").performClick()
            compose.onNodeWithText("Using $label\nRequested engine · WebKit").assertIsDisplayed()
            compose.runOnIdle {
                assertSame(live, current)
                assertEquals(Engine.Gecko, live.engine)
                assertEquals("WebKit", side.globalEngine)
                assertNull(replacement)
            }
        }

    @Test
    fun candidateAttachesOnceWhileTheOriginalRemainsAvailable() =
        window(factory = { Surface() }) {
            compose.runOnIdle {
                action(Action.GLOBAL_ENGINE, "", "Gecko")
                runBlocking { drain() }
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
                assertFalse(page.visible)
                assertTrue((page.driver as Surface).muted)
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
                assertFalse(candidate.muted)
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

    private fun row(name: String) =
        compose.onNodeWithText(name).fetchSemanticsNode().boundsInRoot.center

    private fun drag(from: Offset, to: Offset, release: Boolean = true) {
        compose.onRoot().performTouchInput {
            down(from)
            advanceEventTime(650)
            moveTo(from, 16)
            moveTo((from + to) / 2f, 64)
            moveTo(to, 64)
            if (release) up()
        }
    }

    private fun selectRows() {
        compose.onNodeWithText("Firefox Source Docs").performTouchInput { longClick() }
        compose.onNodeWithText("Select tabs").performScrollTo().performClick()
        compose.onNodeWithText("The Paris Review").performClick()
        compose.onNodeWithText("2 selected").assertIsDisplayed()
    }

    @Test
    fun touchSelectionDragsInTreeOrderAndRevealsACollapsedParent() =
        window("Dusk") {
            val first = side.rows.first()
            val initial = side.rows.takeLast(2)
            compose.runOnIdle {
                revealing = true
                collapse(first.id)
            }
            selectRows()
            compose.onRoot().saveScreen("multi-select")
            drag(row("Firefox Source Docs"), row(first.title))
            compose.runOnIdle {
                runBlocking { drain() }
                assertEquals(
                    initial.map { it.id },
                    side.rows.filter { it.parentId == first.id }.takeLast(2).map { it.id },
                )
                assertFalse(selection.enabled)
                assertFalse(first.id in folded)
                assertTrue(selected.isBlank())
            }
        }

    @Test
    fun multiTabMenuCanUseTheFolderPickerOrCreateASiblingGroup() = window {
        compose.runOnIdle { revealing = true }
        selectRows()
        compose.onNodeWithContentDescription("Selection options").performClick()
        compose.onRoot().saveScreen("multi-menu")
        compose.onNodeWithText("Add to folder…").performClick()
        compose.onNodeWithText("Inside folder").assertIsSelected()
        compose.onNodeWithText("Inspiration").performClick()
        compose.runOnIdle {
            runBlocking { drain() }
            val folder = side.rows.first { it.title == "Inspiration" }
            assertEquals(listOf(folder.id, folder.id), side.rows.takeLast(2).map { it.parentId })
        }
        selectRows()
        compose.onNodeWithText("The Paris Review").performTouchInput { longClick() }
        compose.onNodeWithText("New folder with selection…").performClick()
        compose.onNode(hasSetTextAction()).performTextInput("References")
        compose.onNodeWithText("Create").performClick()
        compose.runOnIdle {
            runBlocking { drain() }
            val folder = side.rows.single { it.title == "References" }
            assertEquals(1u, folder.depth)
            assertEquals(
                listOf("The Paris Review", "Firefox Source Docs"),
                side.rows.filter { it.parentId == folder.id }.map { it.title },
            )
            assertTrue(selected.isBlank())
        }
    }

    @Test
    fun closingASelectionKeepsLocalDraftsAndRestoresInSidebarOrder() =
        window(factory = { Surface(it) }) {
            val original = compose.runOnIdle {
                val (first, last) = side.rows.takeLast(2)
                core.splitTabs(first.id, last.id, true)
                observe()
                side.rows
            }
            val first = original.takeLast(2).first()
            val draft = compose.runOnIdle {
                select(first.id)
                val page = checkNotNull(current)
                page.userInput()
                runBlocking { drain() }
                revealing = true
                page
            }
            selectRows()
            fun review() {
                compose.onNodeWithContentDescription("Selection options").performClick()
                compose.onNodeWithText("Close selected tabs…").performScrollTo().performClick()
                compose.runOnIdle { runBlocking { drain() } }
                compose.onNodeWithText("Close 2 tabs?").assertIsDisplayed()
            }
            review()
            compose.onRoot().saveScreen("multi-close")
            compose.onNodeWithText("Cancel").performClick()
            compose.runOnIdle {
                assertTrue(selection.enabled)
                assertEquals(original, side.rows)
            }
            review()
            compose.onNodeWithText("Close tabs").performClick()
            compose.runOnIdle {
                runBlocking { drain() }
                assertFalse(selection.enabled)
                assertEquals(original.dropLast(2), side.rows)
                assertSame(draft, current)
                assertEquals(selected, recovered.single())
                assertEquals(2, core.savedTabs(side.spaceId).size)
                restore()
                runBlocking { drain() }
                assertEquals(original.map { it.url }, side.rows.map { it.url })
                assertEquals(original.last().url, current?.url)
                assertNotEquals(original.last().id, selected)
                val restored = checkNotNull(layout)
                assertEquals(side.rows.takeLast(2).map { it.id }, restored.panes.map { it.tab })
                assertTrue(restored.dividers.single().vertical)
                assertFalse(tabs.containsKey(restored.panes.first().tab))
                assertTrue(tabs[recovered.single()] === draft && draft.edited)
                assertTrue(core.savedTabs(side.spaceId).isEmpty())
            }
        }

    @Test
    fun selectionMakesAStackWithoutFetchingHiddenPanes() =
        window(factory = { Surface(it) }) {
            compose.runOnIdle { revealing = true }
            selectRows()
            compose.onNodeWithContentDescription("Selection options").performClick()
            compose.onNodeWithText("Split top and bottom").performClick()
            compose.runOnIdle {
                runBlocking { drain() }
                assertEquals("The Paris Review", row?.title)
                val split = checkNotNull(layout)
                assertEquals(2, split.panes.size)
                assertTrue(split.dividers.first().vertical)
                assertFalse(tabs.containsKey(split.panes.last().tab))
                assertFalse(selection.enabled)
                assertFalse(revealing)
            }
        }

    @Test
    fun folderMenuAddsASubfolderInPlace() = window {
        compose.runOnIdle { revealing = true }
        compose.onNodeWithText("Reading list").performTouchInput { longClick() }
        compose.onNodeWithText("New subfolder").performClick()
        compose.onNode(hasSetTextAction()).performTextInput("Tutorials")
        compose.onNodeWithText("Create").performClick()
        compose.runOnIdle {
            runBlocking { drain() }
            assertEquals(
                side.rows.first().id,
                side.rows.single { it.title == "Tutorials" }.parentId,
            )
        }
    }

    @Test
    fun draggingPastThePhoneSheetCanChooseAnyEdgeBeforeReleasing() =
        window(factory = { Surface(it) }) {
            val first = side.rows.single { it.title == "The Paris Review" }.id
            val second = side.rows.single { it.title == "Firefox Source Docs" }.id
            compose.runOnIdle {
                select(first)
                revealing = true
            }
            drag(row("Firefox Source Docs"), Offset(398f, 350f), false)
            compose.runOnIdle {
                assertTrue(paneDrag.engaged)
                assertEquals(SplitEdge.RIGHT, paneDrag.target?.edge)
                assertNull(core.layout(first))
            }
            compose.onRoot().performTouchInput { moveTo(Offset(210f, 78f), 100) }
            compose.runOnIdle { assertEquals(SplitEdge.TOP, paneDrag.target?.edge) }
            compose.onRoot().performTouchInput { moveTo(Offset(45f, 396f), 100) }
            compose.runOnIdle { assertEquals(SplitEdge.LEFT, paneDrag.target?.edge) }
            compose.onRoot().performTouchInput { moveTo(Offset(185f, 757f), 100) }
            compose.runOnIdle { assertEquals(SplitEdge.BOTTOM, paneDrag.target?.edge) }
            compose.onRoot().saveScreen("split-edge")
            compose.onRoot().performTouchInput { up() }
            compose.runOnIdle {
                runBlocking { drain() }
                val saved = requireNotNull(core.layout(first))
                assertEquals(listOf(first, second), saved.panes.map { it.tab })
                assertTrue(saved.dividers.single().vertical)
                assertEquals(second, selected)
                assertFalse(paneDrag.engaged || revealing)
            }
        }

    @Test
    fun aPeerResizingTheTargetCancelsAPaneDropOnRelease() =
        window(right = true, factory = { Surface(it) }) {
            val mdn = side.rows.single { it.title == "MDN Web Docs" }.id
            compose.runOnIdle {
                select(mdn)
                revealing = true
            }
            drag(row("Firefox Source Docs"), Offset(18f, 438f), false)
            compose.runOnIdle {
                assertEquals(SplitEdge.LEFT, paneDrag.target?.edge)
                val grid = requireNotNull(layout)
                core.setDivider(grid.gridId, grid.revision, grid.dividers.single().id, 60u, false)
                observe()
            }
            compose.onRoot().performTouchInput { up() }
            compose.runOnIdle {
                runBlocking { drain() }
                assertEquals(2, core.layout(mdn)?.panes?.size)
                assertTrue(revealing && !paneDrag.engaged)
            }
        }

    @Test
    fun aPhoneMapOpensEachPaneOfAnInactiveNestedSplit() =
        window(factory = { Surface(it) }) {
            val names = listOf("Tasks", "Meeting notes", "Workspace")
            val ids = compose.runOnIdle {
                val ids = names.mapIndexed { i, name ->
                    val page = core.openUrl(side.spaceId, "https://work.test/$i")
                    core.describe(page.id, page.navigationId, name)
                    page.id
                }
                core.splitTabs(ids[0], ids[1], false)
                core.splitTabs(ids[1], ids[2], true)
                observe()
                revealing = true
                ids
            }
            fun cell(i: Int) = compose.onNodeWithText(names[i])
            val (left, top, bottom) =
                names.indices.map { cell(it).fetchSemanticsNode().boundsInRoot }
            assertTrue(left.right < top.left)
            assertTrue(top.bottom < bottom.top)
            assertEquals(left.top, top.top, 1f)
            assertEquals(left.bottom, bottom.bottom, 1f)
            assertEquals(top.left, bottom.left, 1f)
            for (i in names.indices) {
                cell(i).assertIsNotSelected().performTouchInput { click() }
                compose.runOnIdle {
                    assertEquals(ids[i], selected)
                    assertEquals(listOf(ids[i]), panes)
                    assertFalse(revealing)
                    revealing = true
                }
                cell(i).assertIsSelected()
                if (i == 1) compose.onRoot().saveScreen("sidebar-map")
            }
            compose.runOnIdle { toggleMark(ids[0]) }
            cell(0).assertIsOn()
            cell(1).assertIsOff().performClick()
            cell(1).assertIsOn()
            compose.runOnIdle {
                assertEquals(ids.take(2).toSet(), selection.ids)
                assertEquals(ids[2], selected)
            }
        }

    @Test
    @Config(qualifiers = "w900dp-h880dp-mdpi")
    fun aDockedDragSubdividesOnlyTheTouchedPane() =
        window(factory = { Surface(it) }) {
            val mdn = side.rows.single { it.title == "MDN Web Docs" }.id
            val new = side.rows.single { it.title == "Firefox Source Docs" }.id
            compose.runOnIdle { select(mdn) }
            compose.runOnIdle { assertTrue(docked) }
            val left = compose.onNodeWithText("The Rust Programming Language")
            val right = compose.onNodeWithText("MDN Web Docs")
            left.assertIsNotSelected()
            right.assertIsSelected()
            val first = left.fetchSemanticsNode().boundsInRoot
            val second = right.fetchSemanticsNode().boundsInRoot
            assertTrue(first.right < second.left)
            assertEquals(first.top, second.top, 1f)
            assertEquals(first.height, second.height, 1f)
            assertTrue(second.height >= 48f)
            left.performTouchInput { click() }
            compose.runOnIdle { assertEquals(panes.first(), selected) }
            right.performTouchInput { click() }
            compose.runOnIdle { assertEquals(mdn, selected) }
            val previous = checkNotNull(layout)
            drag(row("Firefox Source Docs"), Offset(750f, 120f), false)
            compose.runOnIdle {
                assertEquals(mdn, paneDrag.target?.tab?.id)
                assertEquals(SplitEdge.TOP, paneDrag.target?.edge)
                assertEquals(2, core.layout(mdn)?.panes?.size)
            }
            compose.onRoot().saveScreen("split-fold")
            compose.onRoot().performTouchInput { up() }
            compose.runOnIdle {
                runBlocking { drain() }
                val saved = checkNotNull(layout)
                assertEquals(3, saved.panes.size)
                assertEquals(previous.panes.first(), saved.panes.first())
                assertEquals(new, saved.panes[1].tab)
                assertEquals(mdn, saved.panes[2].tab)
                assertEquals(0.5f, saved.panes[2].top)
                assertEquals(listOf(previous.panes.first().tab, new, mdn), panes)
            }
        }

    @Test
    @Config(qualifiers = "w900dp-h880dp-mdpi")
    fun aDockedDragBelowTheSecondPaneKeepsEveryTabInView() =
        window(factory = { Surface(it) }) {
            val mdn = side.rows.single { it.title == "MDN Web Docs" }.id
            val added = side.rows.single { it.title == "Firefox Source Docs" }.id
            compose.runOnIdle { select(mdn) }
            drag(row("Firefox Source Docs"), Offset(750f, 790f), false)
            compose.runOnIdle {
                assertEquals(mdn, paneDrag.target?.tab?.id)
                assertEquals(SplitEdge.BOTTOM, paneDrag.target?.edge)
            }
            compose.onRoot().performTouchInput { up() }
            compose.runOnIdle {
                runBlocking { drain() }
                assertEquals(checkNotNull(layout).panes.map { it.tab }, panes)
                assertEquals(listOf(mdn, added), panes.drop(1))
                assertEquals(mdn, selected)
            }
            compose.onRoot().saveScreen("nested-bottom")
            val tree = checkNotNull(layout)
            val outside = tree.panes.first().tab
            val nested = compose.runOnIdle {
                val shown = shownPanes()
                val (left, above, below) = listOf(outside, mdn, added).map { shown.getValue(it) }
                assertEquals(above.width, below.width, 1f)
                assertEquals(left.width, above.width, 1f)
                assertEquals(left.height, above.height + below.height + 8, 1f)
                assertEquals(8f, below.top - above.bottom, 1f)
                assertEquals(8f, above.left - left.right, 1f)
                Offset(above.center.x, above.bottom + 4)
            }
            compose.onAllNodesWithContentDescription("Resize split").assertCountEquals(2)
            compose.onRoot().performTouchInput { swipe(nested, nested + Offset(0f, 108f)) }
            compose.runOnIdle {
                runBlocking { drain() }
                val resized = checkNotNull(layout)
                assertEquals(tree.dividers.first(), resized.dividers.first())
                assertEquals(tree.panes.first(), resized.panes.first())
                assertTrue(resized.dividers.last().firstPercent > 55u)
                select(outside)
                assertEquals(listOf(outside, mdn, added), panes)
            }
            // Moving the outer divider keeps the proportions of the split inside it.
            val before = compose.runOnIdle { shownPanes() }
            val outer = before.getValue(outside).let { Offset(it.right + 4, it.center.y) }
            compose.onRoot().performTouchInput { swipe(outer, outer - Offset(150f, 0f)) }
            compose.runOnIdle {
                runBlocking { drain() }
                val moved = checkNotNull(layout)
                assertTrue(moved.dividers.first().firstPercent < 35u)
                assertEquals(1, moved.dividers.map { it.firstPercent }.drop(1).distinct().size)
                val now = shownPanes()
                assertTrue(now.getValue(mdn).width > before.getValue(mdn).width + 100)
                assertEquals(before.getValue(mdn).height, now.getValue(mdn).height, 1f)
                assertEquals(before.getValue(added).top, now.getValue(added).top, 1f)
            }
        }

    private fun BrowserState.shownPanes() =
        paneDrag.slots.values
            .filter { it.second.isAttached }
            .associate { it.first to it.second.boundsInRoot() }

    private fun BrowserState.nestSplit(): List<String> {
        val tabs =
            listOf("ridge", "lake", "hill").map {
                core.openUrl(side.spaceId, "https://$it.test/").id
            }
        core.splitTabs(tabs[0], tabs[1], false)
        core.splitTabs(tabs[1], tabs[2], true)
        val grid = checkNotNull(core.layout(tabs[0]))
        core.setDivider(grid.gridId, grid.revision, grid.dividers.first().id, 10u, false)
        observe()
        select(tabs[2])
        return tabs
    }

    @Config(qualifiers = "w900dp-h880dp-hdpi")
    @Test
    fun aDockedMapFollowsDividerChangesWithoutShrinkingTouchTargets() =
        window(factory = { Surface(it) }) {
            val ids = compose.runOnIdle { nestSplit() }
            val narrow = compose.onNodeWithContentDescription("ridge.test")
            narrow.assertHasClickAction().assertIsNotSelected()
            val target = with(compose.density) { 48.dp.toPx() }
            assertTrue(narrow.fetchSemanticsNode().boundsInRoot.width >= target)
            narrow.performTouchInput { click() }
            narrow.assertIsSelected()
            compose.runOnIdle {
                assertEquals(ids.first(), selected)
                assertEquals(ids, panes)
                val grid = checkNotNull(layout)
                core.setDivider(grid.gridId, grid.revision, grid.dividers.first().id, 60u, false)
                observe()
            }
            fun cell(name: String) = compose.onNode(hasText(name) and hasStateDescription("Split"))
            val left = cell("ridge.test").assertIsSelected()
            val top = cell("lake.test")
            val bottom = cell("hill.test")
            val a = left.fetchSemanticsNode().boundsInRoot
            val b = top.fetchSemanticsNode().boundsInRoot
            val c = bottom.fetchSemanticsNode().boundsInRoot
            val gap = b.left - a.right
            assertEquals((b.right - a.left + gap) * .6f, a.width + gap, 1f)
            assertEquals(a.height, b.height + c.height + gap, 1f)
            assertTrue(b.height >= target)
            top.performTouchInput { click() }
            top.assertIsSelected()
            compose.runOnIdle {
                assertEquals(ids[1], selected)
                assertEquals(ids, panes)
            }
            compose.onRoot().saveScreen("sidebar-map-unfolded")
        }

    @Config(qualifiers = "w772dp-h740dp-mdpi")
    @Test
    fun foldingKeepsTheFocusedPageAndRestoresEveryPane() {
        val width = mutableStateOf(772.dp)
        val height = mutableStateOf(740.dp)
        window(
            factory = { Surface(it) },
            viewport = { Modifier.requiredSize(width.value, height.value) },
        ) {
            val tabs = compose.runOnIdle { nestSplit() }
            val page = checkNotNull(current)
            val surface = compose.runOnIdle { page.driver as Surface }
            compose.onAllNodesWithContentDescription("Resize split").assertCountEquals(2)
            compose.onNodeWithText("3/3").assertDoesNotExist()
            compose.onRoot().saveScreen("split-unfolded")
            val open = compose.runOnIdle {
                assertEquals(tabs, panes)
                val shown = shownPanes()
                // A 10% pane has its real size, as on the desktop.
                val whole = shown.getValue(tabs[1]).right - shown.getValue(tabs[0]).left + 8
                assertEquals(whole * .1f - 8, shown.getValue(tabs[0]).width, 1f)
                shown
            }
            // The keyboard takes half of the window. Every pane stays.
            compose.runOnIdle { height.value = 380.dp }
            compose.runOnIdle {
                assertEquals(tabs, panes)
                height.value = 740.dp
            }
            compose.runOnIdle { width.value = 390.dp }
            compose.onNodeWithContentDescription("Resize split").assertDoesNotExist()
            compose.onNodeWithText("3/3").assertIsDisplayed()
            compose.runOnIdle {
                assertEquals(listOf(tabs[2]), panes)
                assertSame(page, current)
                width.value = 772.dp
            }
            compose.runOnIdle {
                assertEquals(tabs, panes)
                assertEquals(open, shownPanes())
                assertSame(page, current)
                assertEquals(1, surface.attached)
                assertEquals(0, surface.releases)
            }
        }
    }

    @Config(qualifiers = "w832dp-h354dp-mdpi")
    @Test
    fun aPhoneOnItsSideShowsOnlyTheFocusedPair() =
        window(factory = { Surface(it) }) {
            val tabs = compose.runOnIdle { nestSplit() }
            compose.onNodeWithContentDescription("Resize split").assertExists()
            compose.onNodeWithText("3/3").assertIsDisplayed()
            compose.runOnIdle {
                assertEquals(tabs.drop(1), panes)
                select(tabs[0])
                assertEquals(tabs.take(2), panes)
            }
            compose.onNodeWithContentDescription("Resize split").assertDoesNotExist()
        }

    @Test
    @Config(qualifiers = "w900dp-h880dp-mdpi")
    fun aDockedDragCanTurnTheSamePairButCannotStealAnotherSplitsPane() =
        window(factory = { Surface(it) }) {
            val mdn = side.rows.single { it.title == "MDN Web Docs" }.id
            val source = side.rows.single { it.title == "Firefox Source Docs" }.id
            val review = side.rows.single { it.title == "The Paris Review" }.id
            val left = checkNotNull(core.layout(mdn)).panes.first().tab
            compose.runOnIdle {
                core.splitTabs(source, review, true)
                observe()
                select(mdn)
            }
            val initial = checkNotNull(layout)
            drag(row("Firefox Source Docs"), Offset(750f, 120f), false)
            compose.runOnIdle { assertNull(paneDrag.target) }
            compose.onRoot().performTouchInput { cancel() }
            drag(row("MDN Web Docs"), Offset(418f, 100f), false)
            compose.runOnIdle {
                assertEquals(left, paneDrag.target?.tab?.id)
                assertEquals(SplitEdge.TOP, paneDrag.target?.edge)
            }
            compose.onRoot().performTouchInput { up() }
            compose.runOnIdle {
                runBlocking { drain() }
                assertEquals(listOf(mdn, left), panes)
                val turned = checkNotNull(layout)
                assertTrue(turned.pair.vertical)
                assertEquals(initial.pair.dividerId, turned.pair.dividerId)
                assertEquals(listOf(source, review), core.layout(source)?.pair?.tabs)
            }
        }

    @Test
    @Config(qualifiers = "w900dp-h880dp-mdpi")
    fun aTabCanLeaveANestedSplitWithoutLosingItsDraft() =
        window(factory = { Surface(it) }) {
            val mdn = side.rows.single { it.title == "MDN Web Docs" }.id
            val added = side.rows.single { it.title == "Firefox Source Docs" }.id
            val original = checkNotNull(core.layout(mdn)).panes.first().tab
            val draft = compose.runOnIdle {
                core.splitTabs(mdn, added, true)
                observe()
                select(mdn)
                checkNotNull(current).also { it.userInput() }
            }
            compose.onNodeWithText("MDN Web Docs").performTouchInput { longClick() }
            compose.onNodeWithText("Remove entire split").assertExists()
            compose.onNodeWithText("Remove tab from split").performScrollTo()
            compose.onRoot().saveScreen("detach")
            compose.onNodeWithText("Remove tab from split").performClick()
            compose.runOnIdle {
                runBlocking { drain() }
                assertSame(draft, current)
                assertTrue(draft.edited)
                assertNull(layout)
                assertEquals(listOf(original, added), core.layout(added)?.panes?.map { it.tab })
            }
            compose.onNodeWithText("Firefox Source Docs").performTouchInput { longClick() }
            compose.onNodeWithText("Remove tab from split").assertDoesNotExist()
            compose.onNodeWithText("Remove split").performScrollTo().performClick()
            compose.runOnIdle {
                runBlocking { drain() }
                assertNull(core.layout(added))
                assertTrue(side.rows.none { it.split })
                assertSame(draft, current)
            }
        }

    @Test
    fun holdingALinkAndDraggingItIntoAFolderCommitsOnRelease() = window {
        compose.runOnIdle { revealing = true }
        val from = row("The Paris Review")
        val to = row("Reading list")
        val initial = side
        val title = side.rows.single { it.title == "The Paris Review" }
        drag(from, to, release = false)
        compose.onRoot().saveScreen("drag")
        compose.runOnIdle {
            runBlocking { drain() }
            assertNull(sheet)
            assertEquals(initial.rows, side.rows)
        }
        compose.onRoot().performTouchInput { up() }
        compose.runOnIdle {
            runBlocking { drain() }
            assertEquals(initial.rows.first().id, side.item(title.id)?.parentId)
            assertEquals(1u, side.item(title.id)?.depth)
            assertTrue(revealing && selected.isEmpty())
        }
        compose.onRoot().saveScreen("dropped")
    }

    @Test
    fun draggingASplitIntoEmptySpaceMovesTheWholeMapToTheEnd() = window {
        compose.runOnIdle { revealing = true }
        val group = side.rows.filter { it.split }
        val last = row(side.rows.last().title)
        drag(row("MDN Web Docs"), last + Offset(0f, 47f))
        compose.runOnIdle {
            runBlocking { drain() }
            assertEquals(group.map { it.id }, side.rows.takeLast(group.size).map { it.id })
            assertEquals(group.map { it.gridId }, side.rows.takeLast(group.size).map { it.gridId })
        }
    }

    @Test
    fun draggingTheFirstPaneBelowTheLastRowMovesTheMapAsOne() = window {
        val group = side.rows.filter { it.split }
        compose.runOnIdle {
            core.placeTabs(
                side.spaceId,
                group.map { it.pick() },
                DropTarget.BEFORE,
                side.rows.last().id,
            )
            observe()
            revealing = true
        }
        val last = side.rows.last()
        val bounds = compose.onNodeWithText(last.title).fetchSemanticsNode().boundsInRoot
        drag(row(group.first().title), Offset(bounds.center.x, bounds.bottom - 5f))
        compose.runOnIdle {
            runBlocking { drain() }
            assertEquals(listOf(last.id) + group.map { it.id }, side.rows.takeLast(3).map { it.id })
            assertTrue(side.rows.takeLast(2).all { it.gridId == group.first().gridId })
        }
    }

    @Test
    fun draggingANestedPaneToTheEndKeepsTheGridAndUnrelatedTabs() = window {
        val (left, top) = side.rows.filter { it.split }
        val bottom = side.rows.single { it.title == "The Web Almanac" }
        val other = side.rows.single { it.title == "The Paris Review" }
        compose.runOnIdle {
            core.relocate(other.id, DropTarget.AFTER, top.id)
            core.relocate(bottom.id, DropTarget.AFTER, other.id)
            core.splitTabs(top.id, bottom.id, true)
            observe()
            revealing = true
        }
        val layout = core.layout(left.id)
        val rest = side.rows.filterNot { it.split }
        drag(row(bottom.title), row(rest.last().title) + Offset(0f, 47f))
        compose.runOnIdle {
            runBlocking { drain() }
            assertEquals(
                rest.map { it.id } + listOf(left.id, top.id, bottom.id),
                side.rows.map { it.id },
            )
            assertEquals(layout, core.layout(left.id))
        }
    }

    @Test
    fun droppingOverTheRightPanePlacesATabAroundTheWholeMap() = window {
        compose.runOnIdle { revealing = true }
        val group = side.rows.filter { it.split }
        val moved = side.rows.single { it.title == "Firefox Source Docs" }
        val folder = group.first().parentId
        fun children() = side.rows.filter { it.parentId == folder }.map { it.id }
        fun rightPane() = compose.onNodeWithText("MDN Web Docs").fetchSemanticsNode().boundsInRoot
        val before = rightPane()
        drag(row(moved.title), Offset(before.center.x, before.top + 6f), release = false)
        compose.onRoot().saveScreen("above-map")
        compose.onRoot().performTouchInput { up() }
        compose.runOnIdle {
            runBlocking { drain() }
            assertEquals(listOf(moved.id) + group.map { it.id }, children())
        }
        val after = rightPane()
        drag(row(moved.title), Offset(after.center.x, after.bottom - 6f))
        compose.runOnIdle {
            runBlocking { drain() }
            assertEquals(group.map { it.id } + moved.id, children())
            assertEquals(group, side.rows.filter { it.split })
        }
    }

    @Test
    fun aDropInANestedMapGapStaysBeforeInterveningRows() = window {
        val (left, top) = side.rows.filter { it.split }
        val bottom = side.rows.single { it.title == "The Web Almanac" }
        val other = side.rows.single { it.title == "The Paris Review" }
        val moved = side.rows.single { it.title == "Firefox Source Docs" }
        compose.runOnIdle {
            core.relocate(other.id, DropTarget.AFTER, top.id)
            core.relocate(bottom.id, DropTarget.AFTER, other.id)
            core.splitTabs(top.id, bottom.id, true)
            observe()
            revealing = true
        }
        fun bounds(title: String) = compose.onNodeWithText(title).fetchSemanticsNode().boundsInRoot
        val upper = bounds(top.title)
        val lower = bounds(bottom.title)
        val gap = Offset(upper.center.x, (upper.bottom + lower.top) / 2f)
        drag(row(moved.title), gap, release = false)
        compose.onRoot().saveScreen("below-map")
        compose.onRoot().performTouchInput { up() }
        compose.runOnIdle {
            runBlocking { drain() }
            assertEquals(
                listOf(left.id, top.id, moved.id, other.id, bottom.id),
                side.rows.filter { it.parentId == left.parentId }.map { it.id },
            )
        }
    }

    @Test
    fun emptyEssentialsLeaveTheFirstMapsRightPaneAvailable() = window {
        val moved = side.rows.single { it.title == "Firefox Source Docs" }
        compose.runOnIdle {
            for (tile in side.essentials) core.relocate(tile.id, DropTarget.SPACE, side.spaceId)
            fun insert(name: String): String {
                val tab = core.openUrl(side.spaceId, "https://$name.test/")
                core.relocate(tab.id, DropTarget.BEFORE, side.rows.first().id)
                return tab.id
            }
            core.splitTabs(insert("one"), insert("two"), false)
            observe()
            revealing = true
        }
        drag(row(moved.title), row("two.test") - Offset(0f, 16f))
        compose.runOnIdle {
            runBlocking { drain() }
            assertTrue(side.essentials.isEmpty())
            assertEquals(moved.id, side.rows.first().id)
        }
    }

    @Test
    fun dragAcrossTheTileGridOrBetweenOrderedRows() =
        window("Dusk") {
            compose.runOnIdle { revealing = true }
            val icon =
                compose
                    .onNodeWithContentDescription("Zen Browser")
                    .fetchSemanticsNode()
                    .boundsInRoot
            val docs = row("Firefox Source Docs")
            drag(docs, icon.center - Offset(13f, 0f))
            compose.runOnIdle {
                runBlocking { drain() }
                assertEquals("Firefox Source Docs", side.essentials[1].title)
            }
            val tile =
                compose
                    .onNodeWithContentDescription("Firefox Source Docs")
                    .fetchSemanticsNode()
                    .boundsInRoot
            drag(tile.center, row("The Paris Review") - Offset(0f, 17f))
            compose.runOnIdle {
                runBlocking { drain() }
                assertEquals("Firefox Source Docs", side.rows[side.rows.size - 2].title)
                assertEquals("The Paris Review", side.rows.last().title)
                assertEquals(4, side.essentials.size)
            }
        }

    @Test
    fun movingOutsideTheSheetCancelsADragWithoutOpeningTheTab() = window {
        compose.runOnIdle { revealing = true }
        val initial = side
        drag(row("Firefox Source Docs"), Offset(405f, 345f))
        compose.runOnIdle {
            runBlocking { drain() }
            assertEquals(initial.rows, side.rows)
            assertNull(sheet)
            assertTrue(revealing && selected.isEmpty())
        }
    }

    @Test
    fun edgeScrollingKeepsAHiddenSourceWhileTheFingerStaysDown() = window {
        compose.runOnIdle {
            repeat(30) {
                val v = core.openUrl(side.spaceId, "https://field.test/note-$it")
                core.describe(v.id, v.navigationId, "Field note $it")
            }
            observe()
            revealing = true
        }
        val point = row("The Paris Review")
        val end = row("New tab")
        val edge = Offset(160f, end.y - 36f)
        val before = side.rows
        drag(point, edge, release = false)
        compose.waitForIdle()
        compose.onRoot().saveScreen("drag-scroll")
        compose.onRoot().performTouchInput {
            moveTo(Offset(120f, 350f), 24)
            up()
        }
        compose.runOnIdle {
            runBlocking { drain() }
            val index = side.rows.indexOfFirst { it.title == "The Paris Review" }
            assertTrue("Dragged index $index", index > 10)
            assertEquals(before.size, side.rows.size)
            assertTrue(selected.isBlank() && sheet == null)
        }
    }

    @Test
    fun aPeerMoveCancelsTheHeldPositionEvenWithinThisSpace() = window {
        compose.runOnIdle { revealing = true }
        val title = side.rows.single { it.title == "The Paris Review" }
        drag(row(title.title), row("Reading list"), release = false)
        compose.runOnIdle {
            core.relocate(
                title.id,
                DropTarget.INSIDE,
                side.rows.first { it.title == "Inspiration" }.id,
            )
            observe()
        }
        compose.onRoot().performTouchInput { up() }
        compose.runOnIdle {
            runBlocking { drain() }
            assertEquals(
                side.rows.first { it.title == "Inspiration" }.id,
                side.item(title.id)?.parentId,
            )
            assertTrue(revealing && sheet == null && selected.isBlank())
        }
    }

    @Test
    fun tappingAnIncomingTabBeforeTheSwipeSettlesOpensItsSpace() =
        window(factory = { Surface(it) }) {
            val travel = side.spaces.first { it.name == "Travel" }.id
            val tab = compose.runOnIdle {
                val visit = core.openUrl(travel, "https://trail.test/")
                core.describe(visit.id, visit.navigationId, "Coastal trail")
                observe()
                revealing = true
                visit.id
            }
            compose.onRoot().performTouchInput {
                down(Offset(318f, 340f))
                moveTo(Offset(240f, 340f), 60)
                moveTo(Offset(48f, 340f), 140)
            }
            compose.onNodeWithText("Coastal trail").assertIsDisplayed()
            compose.runOnIdle { assertNotEquals(travel, side.spaceId) }
            // Invoke the same row action TalkBack can send during a partial swipe.
            compose
                .onNodeWithText("Coastal trail")
                .performSemanticsAction(androidx.compose.ui.semantics.SemanticsActions.OnClick)
            compose.onRoot().performTouchInput { cancel() }
            compose.runOnIdle {
                assertEquals(travel, side.spaceId)
                assertEquals(tab, selected)
            }
        }

    @Test
    fun ordinaryVerticalScrollingAndSpaceSwipesNeverMoveATab() = window {
        compose.runOnIdle {
            repeat(24) {
                val v = core.openUrl(side.spaceId, "https://field.test/route-$it")
                core.describe(v.id, v.navigationId, "Route $it")
            }
            observe()
            revealing = true
        }
        val id = side.spaceId
        val initial = side.rows
        compose.onRoot().performTouchInput { swipe(Offset(150f, 490f), Offset(150f, 190f), 290) }
        compose.onNodeWithText("Route 1").assertIsDisplayed()
        compose.onRoot().performTouchInput { swipe(Offset(330f, 360f), Offset(20f, 360f), 250) }
        compose.runOnIdle {
            runBlocking { drain() }
            assertEquals("Travel", side.spaceName)
            assertEquals(initial, core.workspace(id).rows)
            assertTrue(sheet == null && selected.isBlank())
        }
    }

    @Test
    fun chooseAPrecisePositionUnderACollapsedFolderWithoutDragging() =
        window("Dusk") {
            val folder = side.rows.single { it.title == "Inspiration" }.id
            compose.runOnIdle {
                revealing = true
                collapse(folder)
            }
            compose.onNodeWithText("The Paris Review").performTouchInput { longClick() }
            compose.onNodeWithText("Move to…").performScrollTo().performClick()
            compose.onNodeWithText("Choose position…").performClick()
            compose.onNodeWithText("After").performClick()
            compose.onNode(hasSetTextAction()).performTextInput("almanac")
            compose.onRoot().saveScreen("position")
            compose.onNodeWithText("The Web Almanac").performClick()
            compose.runOnIdle {
                runBlocking { drain() }
                val i = side.rows.indexOfFirst { it.title == "The Web Almanac" }
                assertEquals("The Paris Review", side.rows[i + 1].title)
                assertEquals(folder, side.rows[i + 1].parentId)
                assertTrue(revealing && sheet == null && selected.isEmpty() && folder !in folded)
            }
        }

    @Test
    fun menuMovesRejectATabThatMovedWhileTheMenuWasOpen() = window {
        val space = side.spaceId
        val folder = side.rows.single { it.title == "Inspiration" }.id
        val paper = side.rows.single { it.title == "The Paris Review" }.id
        val docs = side.rows.single { it.title == "Firefox Source Docs" }.id
        val tile = side.essentials.first().id
        val travel = side.spaces.single { it.name == "Travel" }.id
        fun choose(id: String, card: Card, option: String, change: () -> Unit) {
            compose.runOnIdle { show(card, id) }
            compose.onNodeWithText(option).performScrollTo()
            compose.runOnIdle { change() }
            compose.onNodeWithText(option).performClick()
            compose.runOnIdle {
                runBlocking { drain() }
                assertNotNull(message)
                assertNull(sheet)
                message = null
            }
        }

        choose(paper, Card.Tab, "Add to Essentials") {
            core.relocate(paper, DropTarget.INSIDE, folder)
        }
        choose(docs, Card.Move, "Travel") { core.relocate(docs, DropTarget.INSIDE, folder) }
        choose(paper, Card.Move, "Top level of ${side.spaceName}") {
            core.relocate(paper, DropTarget.AFTER, docs)
        }
        choose(tile, Card.Tab, "Remove from Essentials") {
            core.relocate(tile, DropTarget.SPACE, travel)
        }

        val rows = core.workspace(space).rows
        assertEquals(folder, rows.single { it.id == paper }.parentId)
        assertEquals(folder, rows.single { it.id == docs }.parentId)
        assertEquals(listOf(tile), core.workspace(travel).rows.map { it.id })
    }

    @Test
    fun relativeMenuMovesRejectATabThatMovedWhileTheMenuWasOpen() = window {
        val space = side.spaceId
        val folder = side.rows.single { it.title == "Inspiration" }.id
        val almanac = side.rows.single { it.title == "The Web Almanac" }.id
        val material = side.rows.single { it.title == "Material Design" }.id
        val paper = side.rows.single { it.title == "The Paris Review" }.id
        val docs = side.rows.single { it.title == "Firefox Source Docs" }.id
        fun choose(id: String, option: String, change: () -> Unit) {
            compose.runOnIdle { show(Card.Tab, id) }
            compose.onNodeWithText(option).performScrollTo()
            compose.runOnIdle {
                change()
                observe()
            }
            compose.onNodeWithText(option).performClick()
            compose.runOnIdle {
                runBlocking { drain() }
                assertNotNull(message)
                assertNull(sheet)
                message = null
            }
        }

        choose(paper, "Move up") { core.relocate(paper, DropTarget.INSIDE, folder) }
        choose(docs, "Move down") { core.relocate(docs, DropTarget.BEFORE, paper) }

        assertEquals(
            listOf(almanac, material, docs, paper),
            core.workspace(space).rows.filter { it.parentId == folder }.map { it.id },
        )

        compose.runOnIdle { show(Card.Tab, paper) }
        compose.onNodeWithText("Move up").performScrollTo().performClick()
        compose.runOnIdle {
            runBlocking { drain() }
            assertNull(message)
            assertNull(sheet)
        }
        assertEquals(
            listOf(almanac, material, paper, docs),
            core.workspace(space).rows.filter { it.parentId == folder }.map { it.id },
        )
    }

    @Test
    fun splitMenuRejectsStaleSplitsAndPartnersButAllowsTitleChanges() =
        window(factory = { Surface(it) }) {
            val mdn = side.rows.single { it.title == "MDN Web Docs" }.id
            val rust = side.rows.single { it.title == "The Rust Programming Language" }.id
            val almanac = side.rows.single { it.title == "The Web Almanac" }.id
            val material = side.rows.single { it.title == "Material Design" }.id
            val paper = side.rows.single { it.title == "The Paris Review" }.id
            val docs = side.rows.single { it.title == "Firefox Source Docs" }.id
            val initial = checkNotNull(core.layout(mdn))
            val divider = initial.dividers.single()

            fun reject(id: String, partner: String, change: () -> Unit) {
                compose.runOnIdle { show(Card.Split, id) }
                compose.onNodeWithText(partner).performScrollTo()
                compose.runOnIdle { change() }
                compose.onNodeWithText(partner).performClick()
                compose.runOnIdle {
                    runBlocking { drain() }
                    assertNotNull(message)
                    assertNull(sheet)
                    message = null
                }
            }

            reject(mdn, "Firefox Source Docs") {
                core.setDivider(
                    initial.gridId,
                    initial.revision,
                    divider.id,
                    35u,
                    divider.vertical,
                )
            }
            val resized = checkNotNull(core.layout(mdn))
            assertEquals(listOf(rust, mdn), resized.panes.map { it.tab })
            assertEquals(35u.toUByte(), resized.dividers.single().firstPercent)
            assertNull(core.layout(docs))

            reject(paper, "Firefox Source Docs") { core.splitTabs(docs, almanac, false) }
            val otherSplit = checkNotNull(core.layout(docs))
            assertEquals(listOf(docs, almanac), otherSplit.panes.map { it.tab })
            assertNull(core.layout(paper))

            reject(paper, "Material Design") { core.relocate(material, DropTarget.AFTER, paper) }
            assertNull(core.layout(paper))
            assertNull(core.layout(material))

            compose.runOnIdle { show(Card.Split, paper) }
            compose.onNodeWithText("Side by side").performScrollTo().performClick()
            compose.onNodeWithText("Stack vertically").assertExists()
            compose.onNodeWithText("Material Design").performScrollTo()
            compose.runOnIdle { core.perform(Action.RENAME, material, "Renamed Material") }
            compose.onNodeWithText("Material Design").performClick()
            compose.runOnIdle {
                core.perform(Action.RENAME, paper, "Renamed Paper")
                runBlocking { drain() }
                assertNull(message)
                assertNull(sheet)
                val pair = checkNotNull(core.layout(paper))
                assertEquals(listOf(paper, material), pair.panes.map { it.tab })
                assertTrue(pair.dividers.single().vertical)
                assertEquals(otherSplit.revision, core.layout(docs)?.revision)
                assertEquals(resized.revision, core.layout(mdn)?.revision)
                assertEquals(paper, selected)
            }
        }

    @Test
    fun updateEntryOnlyAppearsInADirectReleaseBuild() = window {
        compose.runOnIdle { show(Card.Settings) }
        val entry = compose.onNodeWithText("Browser updates")
        if (BuildConfig.RELEASE_UPDATES) {
            entry.performScrollTo().performClick()
            compose.onNodeWithText("Check for updates").assertIsDisplayed()
            compose.onNodeWithText("Settings").performClick()
            compose.runOnIdle { assertEquals(Card.Settings, sheet?.card) }
        } else entry.assertDoesNotExist()
    }

    @Test
    fun automaticClearingNamesTheAffectedSpacesBeforeSavingADayLimit() = window {
        val original = compose.runOnIdle {
            show(Card.Settings)
            tabs.toMap()
        }
        val interval = "Clear site data automatically"
        compose.onNodeWithText(interval).performScrollTo().performClick()
        compose.onNodeWithText("all ordinary Spaces", substring = true).assertIsDisplayed()
        compose.onRoot().saveScreen("site-interval")
        compose.onNodeWithText("7 days").performClick()
        compose.runOnIdle {
            runBlocking { drain() }
            assertEquals(7, siteDays)
            assertEquals(Card.Settings, sheet?.card)
            assertEquals(original, tabs.toMap())
            assertTrue(tabs.values.all { it.alive })
        }
        compose.onNodeWithText("7 days").performScrollTo().assertIsDisplayed()
        compose.onNodeWithText(interval).performClick()
        compose.onNodeWithText("Off").performClick()
        compose.runOnIdle {
            runBlocking { drain() }
            assertEquals(0, siteDays)
        }
    }

    @Test
    fun oneHandedSidebarAndFinder() = window {
        compose.onRoot().saveScreen("locked-edge")
        compose.onNodeWithContentDescription("Show sidebar").performTouchInput {
            swipe(center, center + Offset(290f, 0f), 260)
        }
        compose.onNodeWithText("New tab").assertIsDisplayed()
        compose
            .onNodeWithContentDescription("Customize", useUnmergedTree = true)
            .assertDoesNotExist()
        compose.onNodeWithContentDescription("Rendering engine").assertDoesNotExist()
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
    fun chooseCurrentAddressesForPinsWithoutMovingTheEssential() =
        window("Dusk") {
            val snapshot =
                zenSource.replace(
                    "\"zenSyncId\":\"a\"",
                    """
                    "zenSyncId":"c","zenWorkspace":"trip","pinned":true,
                    "entries":[{"url":"https://lake.test/article"}],
                    "_zenPinnedInitialState":{"entry":{"url":"https://lake.test/"}}},
                    {"zenSyncId":"a","pinned":true,
                     "_zenPinnedInitialState":{"entry":{"url":"https://ridge.test/home"}}
                    """
                        .trimIndent(),
                )
            compose.runOnIdle { runBlocking { imports.review { snapshot.byteInputStream() } } }
            val use = "Use Current for 2 pins"
            compose.onNodeWithText(use).performScrollTo().performClick()
            compose.onRoot().saveScreen("zen-pins")
            compose.onNodeWithText("Use Pinned for 2 pins").performScrollTo().performClick()
            compose.onNodeWithText(use).performScrollTo().performClick()
            compose.onNodeWithText("Import").performClick()
            compose.runOnIdle {
                runBlocking { drain() }
                assertEquals("https://lake.test/", side.essentials.last().url)
                assertEquals(
                    listOf("https://lake.test/article", "https://ridge.test/"),
                    side.rows.map { it.url },
                )
            }
        }

    @Test
    fun twoFileZenReviewShowsOpenTabsCountAndOmitsOnlyPinsHint() =
        window("Dusk") {
            val pinnedOnly =
                zenSource.replace(
                    "\"zenWorkspace\":\"trip\"",
                    "\"zenWorkspace\":\"trip\",\"pinned\":true",
                )
            val emptyOpen =
                """
                {
                  "session":{"lastUpdate":1798333200000},
                  "windows":[{
                    "spaces":[{"uuid":"trip","name":"Travel journal"}],
                    "tabs":[{"zenSyncId":"a","zenWorkspace":"trip","entries":[{"url":"https://ridge.test/"}]}]
                  }]
                }
                """
                    .trimIndent()
            val firstUri = android.net.Uri.parse("content://test.mellownext/zen-pinned")
            val secondUri = android.net.Uri.parse("content://test.mellownext/zen-empty-open")

            compose.runOnIdle {
                runBlocking { imports.review(firstUri) { pinnedOnly.byteInputStream() } }
            }
            compose
                .onNodeWithText("The only new tabs were pinned in Zen.", substring = true)
                .performScrollTo()
                .assertIsDisplayed()
            compose.onNodeWithText("Add open tabs…").performScrollTo().assertIsDisplayed()
            compose.runOnIdle { dismiss() }

            compose.runOnIdle {
                runBlocking {
                    imports.reviewPair(
                        first = firstUri,
                        second = secondUri,
                        openFirst = { pinnedOnly.byteInputStream() },
                        openSecond = { emptyOpen.byteInputStream() },
                    )
                }
            }
            compose.onNodeWithText("Session file · 0 new · ", substring = true).assertIsDisplayed()
            compose.onRoot().saveScreen("zen-pair")
            compose
                .onNodeWithText("The only new tabs were pinned in Zen.", substring = true)
                .assertDoesNotExist()
            compose.onNodeWithText("Add open tabs…").assertDoesNotExist()
            compose.runOnIdle { dismiss() }
        }

    @Test
    fun isolatedChooserAndEmptyResultOfferAddOpenTabsForOneFileOnly() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            core.createIsolated("Workshop").use { workshop ->
                val state = BrowserState(workshop)
                var addClicks = 0
                try {
                    activity.get().setContent {
                        MellowTheme("Dusk") {
                            MobileWindow(
                                state,
                                MobileActions(addOpenTabs = { addClicks++ }),
                                Modifier.fillMaxSize(),
                            )
                        }
                    }
                    val firstUri = android.net.Uri.parse("content://test.mellownext/iso-first")
                    val secondUri = android.net.Uri.parse("content://test.mellownext/iso-second")

                    // Empty isolated result still offers Add open tabs….
                    compose.runOnIdle {
                        runBlocking {
                            state.imports.review(firstUri) { zenSource.byteInputStream() }
                        }
                    }
                    compose.onNodeWithText("Nothing new to import").assertIsDisplayed()
                    compose.onNodeWithText("Add open tabs…").performScrollTo().performClick()
                    assertEquals(1, addClicks)
                    compose.runOnIdle { state.dismiss() }

                    // One-file isolated chooser offers Add open tabs….
                    val withContainer =
                        zenSource.replace(
                            "\"zenWorkspace\":\"trip\"",
                            "\"zenWorkspace\":\"trip\",\"userContextId\":4",
                        )
                    compose.runOnIdle {
                        runBlocking {
                            state.imports.review(firstUri) { withContainer.byteInputStream() }
                        }
                    }
                    compose.onNodeWithText("Container 4").assertIsDisplayed()
                    compose.onNodeWithText("Add open tabs…").assertIsDisplayed().performClick()
                    assertEquals(2, addClicks)
                    compose.runOnIdle { state.dismiss() }

                    // Two-file isolated chooser hides Add open tabs….
                    compose.runOnIdle {
                        runBlocking {
                            state.imports.reviewPair(
                                first = firstUri,
                                second = secondUri,
                                openFirst = { withContainer.byteInputStream() },
                                openSecond = { zenOpenTabs.byteInputStream() },
                            )
                        }
                    }
                    compose.onNodeWithText("Container 4").assertIsDisplayed()
                    compose.onNodeWithText("Add open tabs…").assertDoesNotExist()
                } finally {
                    activity.pause().stop().destroy()
                    state.close()
                }
            }
        }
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
    fun videoStaysAttachedAcrossFoldAndPeerLayoutChanges() {
        val width = mutableStateOf(772.dp)
        window(
            "Dusk",
            factory = { Surface(it) },
            viewport = { Modifier.requiredWidth(width.value) },
        ) {
            compose.runOnIdle {
                val one = core.openUrl(side.spaceId, "https://ridge.test/watch")
                val two = core.openUrl(side.spaceId, "https://lake.test/watch")
                core.splitTabs(one.id, two.id, false)
                observe()
                select(two.id)
            }
            compose.onNodeWithContentDescription("Resize split").assertExists()
            val page = current!!
            val video = page.driver as Surface
            val companion = panes.first { it != page.id }
            var exits = 0

            fun stillPlaying() {
                compose.runOnIdle {
                    assertSame(page, current)
                    assertSame(video, fullscreen?.driver)
                    assertTrue(page.focused && page.visible)
                    assertEquals(1, video.attached)
                    assertEquals(0, video.releases)
                    assertEquals(0, exits)
                }
                compose.onNodeWithContentDescription("Resize split").assertDoesNotExist()
            }

            compose.runOnIdle {
                page.committed(page.url, true)
                page.finished(true)
                page.presentFullscreen(video, null) { exits++ }
            }
            stillPlaying()
            compose.runOnIdle { width.value = 390.dp }
            stillPlaying()
            compose.runOnIdle {
                assertFalse(wide)
                width.value = 772.dp
            }
            stillPlaying()
            compose.runOnIdle {
                assertTrue(wide)
                val grid = checkNotNull(layout)
                core.setDivider(grid.gridId, grid.revision, grid.dividers.single().id, 60u, true)
                observe()
            }
            stillPlaying()
            compose.runOnIdle {
                core.closeTab(companion)
                observe()
                assertNull(layout)
            }
            stillPlaying()
            compose.runOnIdle {
                val third = core.openUrl(side.spaceId, "https://hill.test/watch")
                core.splitTabs(page.id, third.id, true)
                observe()
            }
            stillPlaying()
            compose.runOnIdle {
                assertTrue(back())
                assertEquals(1, exits)
            }
            compose.onNodeWithContentDescription("Resize split").assertExists()
            compose.runOnIdle {
                assertTrue(checkNotNull(layout).dividers.single().vertical)
                assertEquals(1, video.attached)
                assertEquals(0, video.releases)
                assertNull(fullscreen)
            }
        }
    }

    @Config(qualifiers = "w772dp-h740dp-mdpi")
    @Test
    fun videoUsesTheUnfoldedDisplayWithoutChangingTheSplit() =
        window("Dusk", factory = { Surface(it) }) {
            compose.runOnIdle {
                val one = core.openUrl(side.spaceId, "https://ridge.test/watch")
                val two = core.openUrl(side.spaceId, "https://lake.test/watch")
                core.splitTabs(one.id, two.id, false)
                observe()
                select(two.id)
            }
            compose.onNodeWithContentDescription("Resize split").assertExists()
            val grid = layout
            val page = current!!
            val video = page.driver as Surface
            val other = tabs.getValue(panes.first { it != page.id })
            var exits = 0
            compose.runOnIdle {
                page.committed(page.url, true)
                page.finished(true)
                page.presentFullscreen(video, null) { exits++ }
                assertNotNull(fullscreen)
            }
            compose.onNodeWithContentDescription("Resize split").assertDoesNotExist()
            compose.onNodeWithContentDescription("Hide sidebar").assertDoesNotExist()
            compose.onNodeWithContentDescription("Show sidebar").assertDoesNotExist()
            compose.runOnIdle {
                assertSame(page, current)
                assertFalse(other.visible)
                assertTrue(page.visible)
                assertTrue(page.focused)
                assertEquals(0, video.releases)
                assertEquals(grid, layout)
                assertTrue(back())
                assertEquals(1, exits)
            }
            compose.onNodeWithContentDescription("Resize split").assertExists()
            compose.onNodeWithContentDescription("Hide sidebar").assertIsDisplayed()
            compose.runOnIdle {
                assertSame(page, current)
                assertEquals(grid, layout)
                assertTrue(other.visible)
                assertEquals(1, video.attached)
                assertNull(fullscreen)
            }
        }

    @Config(qualifiers = "w772dp-h740dp-mdpi")
    @Test
    fun unfoldedTabletDocksAutomatically() =
        window("Dusk") {
            compose.onNodeWithContentDescription("Hide sidebar").assertIsDisplayed()
            compose.onAllNodesWithText("Search or enter an address").assertCountEquals(1)
            compose.onNodeWithContentDescription("Customize").assertIsDisplayed()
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
            compose.onNodeWithText("Search or enter an address").assertIsDisplayed()
        }

    @Config(qualifiers = "w832dp-h354dp-mdpi")
    @Test
    fun shortLandscapeRetainsTabSpace() =
        window("Rose") {
            compose.onNodeWithContentDescription("New tab").assertIsDisplayed()
            compose.onNodeWithText("Reading list").assertIsDisplayed()
            compose.onAllNodesWithText("Search or enter an address").assertCountEquals(1)
            compose.onRoot().saveScreen("landscape")
        }

    private fun swipeNext(visibleTab: String) {
        compose
            .onNode(
                SemanticsMatcher.keyIsDefined(SemanticsProperties.HorizontalScrollAxisRange) and
                    hasAnyDescendant(hasText(visibleTab))
            )
            .performTouchInput {
                swipe(Offset(right * 0.9f, centerY), Offset(left + width * 0.1f, centerY), 250)
            }
    }

    @Config(qualifiers = "w772dp-h740dp-mdpi")
    @Test
    fun dockedFooterAndPagerSwitchAcrossOrdinaryAndIsolatedSpaces() = crowdedSpaces()

    @Config(qualifiers = "w320dp-h720dp-mdpi")
    @Test
    fun narrowSidebarWithLargeTextSwitchesPastTwelveSpaces() = crowdedSpaces(narrow = true)

    @Config(qualifiers = "w832dp-h354dp-mdpi")
    @Test
    fun shortSidebarCanStillReachOpenSpacesWithoutTheFooter() = crowdedSpaces(short = true)

    private fun crowdedSpaces(narrow: Boolean = false, short: Boolean = false) {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val spaces =
                listOf(core.sidebar().spaceId) + (2..12).map { core.createSpace("Space $it") }
            val homeName = core.sidebar().spaceName
            for (index in listOf(1, 6, 12)) {
                val tab = core.openUrl(spaces[index - 1], "https://space$index.test/")
                core.describe(tab.id, tab.navigationId, "Tab $index")
            }

            val root = BrowserState(core, profiles = false)
            val partitions = BrowserPartitions(root)
            try {
                fun openField(name: String) = runBlocking {
                    partitions.open(null, "Field $name", chromium = false)
                    val state = partitions.current
                    val tab = state.core.openUrl("", "https://${name.lowercase()}.test/")
                    state.core.describe(tab.id, tab.navigationId, "$name tab")
                    state.observe()
                    partitions.main()
                    state
                }
                val alpha = openField("Alpha")
                val beta = openField("Beta")
                root.observe()
                assertEquals(14, partitions.spaces().size)
                activity.get().setContent {
                    val state = partitions.current
                    MellowTheme(state.prefs.appearance) {
                        key(state) {
                            val actions =
                                remember(state) {
                                    MobileActions(
                                        factory = { Surface(it) },
                                        leave = { partitions.main() },
                                        lock = { if (state.separate) partitions.lock(state) },
                                    )
                                }
                            val density = LocalDensity.current
                            val text =
                                if (narrow || short) Density(density.density, 1.5f) else density
                            CompositionLocalProvider(LocalDensity provides text) {
                                MobileWindow(state, actions, Modifier.fillMaxSize())
                            }
                        }
                    }
                }

                fun footer(visibleLabel: String) =
                    compose.onNode(
                        hasScrollAction() and hasAnyChild(hasContentDescription(visibleLabel))
                    )

                fun reveal() {
                    if (narrow && !compose.runOnIdle { partitions.current.revealing })
                        compose.onNodeWithContentDescription("Show sidebar").performClick()
                }
                compose.runOnIdle { assertEquals(!narrow, root.docked) }
                reveal()
                if (short) {
                    compose.onNodeWithContentDescription(homeName).assertDoesNotExist()
                    compose.onNodeWithText(homeName).performClick()
                    compose.onNodeWithText("Field Beta").performScrollTo().assertIsDisplayed()
                    compose.onNodeWithText("Space 12").performScrollTo().performClick()
                    compose.onNodeWithText("Tab 12").assertIsDisplayed()
                    swipeNext("Tab 12")
                    compose.runOnIdle { assertSame(alpha, partitions.current) }
                    compose.onNodeWithText("Alpha tab").assertIsDisplayed()
                    compose.onRoot().saveScreen("short-large-spaces")
                    compose.onNodeWithText("Field Alpha").performClick()
                    compose.onNodeWithText("Lock Space").performScrollTo().performClick()
                    compose.runOnIdle { assertSame(root, partitions.current) }
                    compose.onNodeWithText("Tab 12").assertIsDisplayed()
                    swipeNext("Tab 12")
                    compose.runOnIdle { assertSame(beta, partitions.current) }
                    compose.onNodeWithText("Beta tab").assertIsDisplayed()
                    return@use
                }
                compose.onNodeWithText("Tab 1").assertIsDisplayed()
                compose
                    .onNodeWithContentDescription(homeName)
                    .assertIsDisplayed()
                    .assertIsSelected()
                compose.onNodeWithContentDescription("Field Beta").assertDoesNotExist()

                footer(homeName).performScrollToIndex(5)
                compose.onNodeWithContentDescription("Space 6").assertIsDisplayed().performClick()
                compose.onNodeWithText("Tab 6").assertIsDisplayed()
                compose.onNodeWithContentDescription("Space 6").assertIsSelected()

                footer("Space 6").performScrollToIndex(13)
                compose.onNodeWithContentDescription("Field Beta").assertIsDisplayed()

                footer("Field Beta").performScrollToIndex(0)
                compose.onNodeWithContentDescription(homeName).assertIsDisplayed().performClick()
                compose.onNodeWithText("Tab 1").assertIsDisplayed()

                footer(homeName).performScrollToIndex(11)
                compose.onNodeWithContentDescription("Space 12").assertIsDisplayed().performClick()
                compose.onNodeWithText("Tab 12").assertIsDisplayed()
                compose.onNodeWithContentDescription("Space 12").assertIsSelected()

                swipeNext("Tab 12")
                compose.onNodeWithText("Field Alpha").assertIsDisplayed()
                compose.onNodeWithText("Alpha tab").assertIsDisplayed()
                compose
                    .onNodeWithContentDescription("Field Alpha")
                    .assertIsDisplayed()
                    .assertIsSelected()
                compose.runOnIdle { assertSame(alpha, partitions.current) }

                footer("Field Alpha").performScrollToIndex(13)
                compose
                    .onNodeWithContentDescription("Field Beta")
                    .assertIsDisplayed()
                    .performClick()
                compose.onNodeWithText("Field Beta").assertIsDisplayed()
                compose.onNodeWithText("Beta tab").assertIsDisplayed()
                compose
                    .onNodeWithContentDescription("Field Beta")
                    .assertIsDisplayed()
                    .assertIsSelected()
                compose.runOnIdle { assertSame(beta, partitions.current) }

                if (narrow) compose.onRoot().saveScreen("narrow-large-spaces")
                compose.onNodeWithText("Field Beta").performClick()
                compose.onNodeWithText("Lock Space").performScrollTo().performClick()
                compose.runOnIdle {
                    assertSame(root, partitions.current)
                    assertEquals(13, partitions.spaces().size)
                    assertTrue(partitions.spaces().none { it.label == "Field Beta" })
                }
                reveal()
                compose.onNodeWithText("Tab 12").assertIsDisplayed()

                footer("Space 12").performScrollToIndex(12)
                compose.onNodeWithContentDescription("Field Beta").assertDoesNotExist()
                compose
                    .onNodeWithContentDescription("Field Alpha")
                    .assertIsDisplayed()
                    .performClick()
                compose.onNodeWithText("Field Alpha").assertIsDisplayed()
                compose.onNodeWithText("Alpha tab").assertIsDisplayed().performClick()
                compose.runOnIdle {
                    runBlocking { alpha.drain() }
                    assertSame(alpha, partitions.current)
                    assertEquals("https://alpha.test/", alpha.current?.url)
                }

                reveal()
                footer("Field Alpha").performScrollToIndex(11)
                compose.onNodeWithContentDescription("Space 12").assertIsDisplayed().performClick()
                compose.onNodeWithText("Tab 12").assertIsDisplayed()
                compose.runOnIdle { assertSame(root, partitions.current) }
            } finally {
                activity.pause().stop().destroy()
                partitions.close()
            }
        }
    }

    @Config(qualifiers = "w772dp-h740dp-mdpi")
    @Test
    fun refusedSpaceSwipeSnapsThePagerBackToTheSelectedSpace() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val home = core.sidebar().spaceId
            val homeTab = core.openUrl(home, "https://space1.test/")
            core.describe(homeTab.id, homeTab.navigationId, "Tab 1")
            val second = core.createSpace("Space 2")
            val secondTab = core.openUrl(second, "https://space2.test/")
            core.describe(secondTab.id, secondTab.navigationId, "Tab 2")

            val root = BrowserState(core, profiles = false)
            val partitions = BrowserPartitions(root)
            try {
                root.observe()
                activity.get().setContent {
                    MellowTheme(root.prefs.appearance) {
                        MobileSidebar(root, Modifier.width(268.dp).fillMaxHeight())
                    }
                }

                compose.onNodeWithText("Tab 1").assertIsDisplayed()
                compose.runOnIdle {
                    root.show(Card.CopyLocal)
                    assertTrue(root.reviewing)
                }

                swipeNext("Tab 1")
                compose.waitForIdle()
                compose.runOnIdle {
                    assertSame(root, partitions.current)
                    assertEquals(home, root.side.spaceId)
                }
                compose.onNodeWithText("Tab 1").assertIsDisplayed()

                compose.runOnIdle {
                    root.dismiss()
                    assertFalse(root.reviewing)
                }
                swipeNext("Tab 1")
                compose.onNodeWithText("Tab 2").assertIsDisplayed()
                compose.runOnIdle { assertEquals(second, root.side.spaceId) }
            } finally {
                activity.pause().stop().destroy()
                partitions.close()
            }
        }
    }
}
