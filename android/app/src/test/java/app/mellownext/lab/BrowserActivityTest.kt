package app.mellownext.lab

import androidx.activity.compose.setContent
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import app.mellownext.core.Action
import app.mellownext.core.DropTarget
import app.mellownext.core.LinkCommand
import app.mellownext.core.LinkStep
import app.mellownext.core.Session
import app.mellownext.core.webAddress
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
class BrowserActivityTest {
    @get:Rule val compose = createEmptyComposeRule()

    // The retained window runs its writer on Android's main dispatcher, which
    // has a different clock than the Compose test rule on Robolectric.
    private fun waitForCore(condition: () -> Boolean) {
        compose.waitUntil(7500) {
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
            condition()
        }
    }

    private fun withReviewPeers(run: (Session, Session) -> Unit) {
        val app = org.robolectric.RuntimeEnvironment.getApplication() as LabApplication
        val temp = java.nio.file.Files.createTempDirectory("review").toFile()
        val profiles = temp.resolve("profiles")
        val relay =
            ProcessBuilder(System.getProperty("mellow.lab"), "local", profiles.path, "2")
                .redirectError(ProcessBuilder.Redirect.INHERIT)
                .start()
        try {
            checkNotNull(relay.inputStream.bufferedReader().readLine())
            val local = app.profiles.open()
            val phone = local.pairProfile(profiles.resolve("peer-1.mellow.json").readBytes())
            app.profiles.replace(local, phone)
            app.profiles.release(local)
            Session.open(temp.resolve("peer").path, profiles.resolve("peer-2.mellow.json").path)
                .use { peer ->
                    run(phone, peer)
                }
        } finally {
            relay.destroy()
            if (!relay.waitFor(5, java.util.concurrent.TimeUnit.SECONDS)) relay.destroyForcibly()
            temp.deleteRecursively()
        }
    }

    private fun reviewScreen(run: (BrowserState) -> Unit) {
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            screen.windowFocusChanged(true)
            val owner = screen.get().owner
            waitForCore { owner.partitions != null && !owner.busy }
            val state = checkNotNull(owner.partitions).root
            compose.runOnIdle { owner.welcome = false }
            run(state)
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun aSidebarCheckReportsOnlyVisibleRenames() = withReviewPeers { phone, peer ->
        val tab = peer.openUrl("", "https://ferry.test/")
        waitForCore { phone.sidebar().rows.singleOrNull()?.id == tab.id }
        peer.setSidebarCheck(true)
        waitForCore { peer.sidebarMark(peer.sidebar().sequence) != null }
        reviewScreen { state ->
            fun button(label: String) {
                val match = hasText(label) and hasClickAction()
                waitForCore { compose.onAllNodes(match).fetchSemanticsNodes().isNotEmpty() }
                compose.onNode(match).performClick()
            }
            fun rename(title: String) {
                peer.perform(Action.RENAME, tab.id, title)
                waitForCore {
                    // Advance the retained writer's 16 ms poll even when
                    // the closed sidebar has no animation to drive it.
                    org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper())
                        .idleFor(java.time.Duration.ofMillis(20))
                    state.side.rows.single().title == title
                }
                assertEquals(0uL, phone.sidebar().pending)
            }
            // The test compositor advances layout on its own. Ask it to
            // actually draw, just as a hardware-backed window would.
            fun draw() {
                compose.waitForIdle()
                compose.onRoot().captureToImage()
                compose.mainClock.advanceTimeBy(80)
            }
            fun replied() = peer.sidebarCheck()?.result?.contains("1 of 1 replied") == true
            compose.runOnIdle {
                state.message = null
                state.show(Card.Sync)
            }
            button("Check sync timing")
            button("Start 2-minute check")
            waitForCore { phone.sidebarMark(state.side.sequence) != null }
            val label = hasText("Sync check", substring = true) and hasClickAction()
            waitForCore { compose.onAllNodes(label).fetchSemanticsNodes().isNotEmpty() }
            compose.onNode(label).assertIsDisplayed()
            rename("North pier")
            draw()
            waitForCore { replied() }
            compose.onNodeWithText("North pier").assertIsDisplayed()
            compose.onNode(label).performClick()
            rename("Harbour")
            draw()
            waitForCore { peer.sidebarCheck()?.result?.contains("0 of 1 replied") == true }
            assertFalse(replied())
            compose.runOnIdle { state.dismiss() }
            draw()
            waitForCore { replied() }
            compose.runOnIdle { state.revealing = false }
            compose.mainClock.advanceTimeBy(500)
            rename("East quay")
            draw()
            waitForCore { peer.sidebarCheck()?.result?.contains("0 of 1 replied") == true }
            compose.runOnIdle { state.revealing = true }
            draw()
            waitForCore { replied() }
            val observations = checkNotNull(peer.sidebarReport())
            assertTrue(observations.contains("3 of 3"))
            assertFalse(observations.contains("North pier"))
            assertFalse(observations.contains("ferry.test"))
            assertNull(phone.sidebarReport())
            phone.perform(Action.RENAME, tab.id, "Return sailing")
            waitForCore { peer.sidebar().rows.single().title == "Return sailing" }
            val mark = checkNotNull(peer.sidebarMark(peer.sidebar().sequence))
            peer.sidebarDrawn(mark.revision, checkNotNull(mark.ticket))
            waitForCore { phone.sidebarCheck()?.result?.contains("1 of 1 replied") == true }
            compose.onNode(label).performClick()
            button("Copy timing report")
            val app = org.robolectric.RuntimeEnvironment.getApplication()
            val clip = checkNotNull(app.clipboard().primaryClip)
            assertEquals(phone.sidebarReport(), clip.getItemAt(0).text.toString())
            assertFalse(clip.getItemAt(0).text.toString().contains("Return sailing"))
            app.clipboard().clearPrimaryClip()
            compose.onNode(label).performClick()
            button("Stop check")
            assertNull(phone.sidebarReport())
            compose.onNode(label).assertDoesNotExist()
            assertEquals(false, phone.sidebarCheck()?.active)
            assertTrue(state.tabs.isEmpty())
        }
    }

    @Test
    fun aReviewShowsBothNamesButNeverReplacesANewerOne() = withReviewPeers { phone, peer ->
        val tab = peer.openUrl("", "https://ferry.test/")
        waitForCore { phone.sidebar().rows.singleOrNull()?.id == tab.id }
        phone.setOnline(false)
        waitForCore { !phone.sidebar().connected }
        phone.perform(Action.RENAME, tab.id, "Ferry at dawn")
        peer.perform(Action.RENAME, tab.id, "South crossing")
        waitForCore { peer.sidebar().pending == 0uL }
        phone.setOnline(true)
        waitForCore { phone.editReviews("").size == 1 }
        reviewScreen { state ->
            fun open(card: Card, name: String) {
                compose.runOnIdle {
                    state.message = null
                    state.show(card)
                }
                val button = hasText("Review conflicts") and hasClickAction()
                compose.waitUntil(7500) {
                    compose.onAllNodes(button).fetchSemanticsNodes().isNotEmpty()
                }
                compose.onNode(button).performClick()
                val change = hasText(name) and hasText("Ferry at dawn") and hasClickAction()
                compose.waitUntil(7500) {
                    compose.onAllNodes(change).fetchSemanticsNodes().isNotEmpty()
                }
                compose.onNode(change).performClick()
                compose.onNode(hasText("Current") and hasText(name)).assertIsDisplayed()
                compose
                    .onNode(hasText("My change") and hasText("Ferry at dawn"))
                    .assertIsDisplayed()
            }
            open(Card.Sync, "South crossing")
            compose.onRoot().saveScreen("name-review")
            peer.perform(Action.RENAME, tab.id, "North crossing")
            waitForCore { phone.sidebar().rows.single().title == "North crossing" }
            compose.onNodeWithText("Use my change").performClick()
            waitForCore { state.message != null }
            assertEquals("North crossing", phone.editReviews("").single().current)
            assertEquals(0uL, phone.sidebar().pending)
            open(Card.History, "North crossing")
            compose.onNodeWithText("Use my change").performClick()
            waitForCore { peer.sidebar().rows.single().title == "Ferry at dawn" }
            assertTrue(phone.editReviews("").isEmpty())
            assertTrue(state.tabs.isEmpty())
        }
    }

    @Test
    fun aReviewCannotMoveAFolderInsideItself() = withReviewPeers { phone, peer ->
        val outer = peer.perform(Action.NEW_FOLDER, "", "Summer")
        val inner = peer.perform(Action.NEW_FOLDER, "", "Ferries")
        waitForCore { phone.sidebar().rows.size == 2 }
        phone.setOnline(false)
        waitForCore { !phone.sidebar().connected }
        phone.relocate(outer, DropTarget.INSIDE, inner)
        peer.relocate(inner, DropTarget.INSIDE, outer)
        waitForCore { peer.sidebar().pending == 0uL }
        phone.setOnline(true)
        waitForCore { phone.editReviews("").size == 1 }
        val invalid = phone.editReviews("").single()
        val reason = checkNotNull(invalid.blocked)
        reviewScreen { state ->
            compose.runOnIdle { state.show(Card.Sync) }
            val review = hasText("Review conflicts") and hasClickAction()
            compose.waitUntil(7500) {
                compose.onAllNodes(review).fetchSemanticsNodes().isNotEmpty()
            }
            compose.onNode(review).performClick()
            val change = hasText(invalid.current) and hasText(invalid.mine) and hasClickAction()
            compose.waitUntil(7500) {
                compose.onAllNodes(change).fetchSemanticsNodes().isNotEmpty()
            }
            compose.onNode(change).performClick()
            compose.onNodeWithText(reason).assertIsDisplayed()
            compose.onNodeWithText("Use my change").assertDoesNotExist()
            compose.onRoot().saveScreen("folder-conflict")
            compose.onNodeWithText("Keep current").performClick()
            waitForCore { phone.editReviews("").isEmpty() }
            assertEquals(0uL, phone.sidebar().pending)
            assertEquals(outer, phone.sidebar().item(inner)?.parentId)
            assertEquals(peer.sidebar().rows, phone.sidebar().rows)
        }
    }

    @Test
    fun personalSetupRetainsTheRequestAcrossRecreation() {
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            val owner = screen.get().owner
            val app = screen.get().application as LabApplication
            waitForCore { owner.partitions != null && !owner.busy }
            val local = app.profiles.open()
            withPersonalRelay(screen.get().cacheDir) { secret ->
                compose.runOnIdle {
                    owner.welcome = false
                    owner.openLink()
                    val first = checkNotNull(owner.link)
                    assertEquals(LinkStep.ENTER, first.step)
                    owner.changeLink(first, LinkCommand.REVIEW, secret)
                }
                waitForCore { owner.link?.step == LinkStep.FIRST && !owner.busy }
                val page = checkNotNull(owner.link)
                assertFalse(local.sidebar().paired)
                screen.recreate()
                compose.waitForIdle()
                assertSame(owner, screen.get().owner)
                assertSame(page, owner.link)
                compose.runOnIdle { owner.changeLink(page, LinkCommand.NEXT, "") }
                waitForCore { owner.link == null && !owner.busy }
                val next = app.profiles.open()
                assertNotSame(local, next)
                assertSame(next, owner.partitions?.root?.core)
                assertEquals(LinkStep.LINKED, next.deviceLink().step)
                waitForCore { next.sidebar().connected }
                compose.runOnIdle {
                    owner.openLink()
                    owner.changeLink(page, LinkCommand.NEXT, "")
                    assertFalse(owner.busy)
                    assertEquals(LinkStep.LINKED, owner.link?.step)
                    owner.dismissLink()
                }
            }
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun aChangedServerNeedsASeparateConfirmationOnTheSameDevice() {
        org.junit.Assume.assumeTrue(System.getProperty("os.name") == "Linux")
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            val owner = screen.get().owner
            fun wait(step: LinkStep?) {
                waitForCore { owner.link?.step == step && !owner.busy }
                compose.waitForIdle()
            }
            fun button(label: String) {
                compose.onNodeWithText(label).performScrollTo().performClick()
            }
            waitForCore { owner.partitions != null && !owner.busy }
            withDirectRelay(screen.get().cacheDir) { secret, renew ->
                compose.runOnIdle {
                    owner.welcome = false
                    owner.openLink()
                    owner.changeLink(checkNotNull(owner.link), LinkCommand.REVIEW, secret)
                }
                wait(LinkStep.FIRST)
                val previous = checkNotNull(owner.link).endpoint
                button("Start sync")
                wait(null)
                val core = checkNotNull(owner.partitions).root.core
                waitForCore { core.sidebar().connected }
                val update = renew()
                waitForCore { !core.sidebar().connected }
                fun review() {
                    compose.runOnIdle { checkNotNull(owner.partitions).root.show(Card.Sync) }
                    button("Update server key")
                    wait(LinkStep.SERVER_ENTRY)
                    compose.onNodeWithText("Scan code").assertExists()
                    compose
                        .onNodeWithContentDescription("Server key change code")
                        .performTextInput(update)
                    button("Review server key")
                    wait(LinkStep.SERVER_REVIEW)
                    assertTrue(checkNotNull(owner.link).endpoint.contains(previous))
                    assertFalse(core.sidebar().connected)
                }
                review()
                button("Cancel")
                wait(null)
                assertEquals(previous, core.deviceLink().endpoint)
                review()
                val preview = checkNotNull(owner.link)
                screen.recreate()
                compose.waitForIdle()
                assertSame(preview, screen.get().owner.link)
                button("Confirm server key change")
                wait(null)
                assertSame(core, checkNotNull(owner.partitions).root.core)
                waitForCore { core.sidebar().connected }
                val current = core.deviceLink().endpoint
                assertNotEquals(previous, current)
                assertTrue(preview.endpoint.endsWith(current))
            }
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun syncPanelLinksTwoProfilesWithoutMergingLocalTabs() {
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        val temp = java.nio.file.Files.createTempDirectory("peer").toFile()
        try {
            val owner = screen.get().owner
            fun wait(step: LinkStep?) {
                waitForCore { owner.link?.step == step && !owner.busy }
                compose.waitForIdle()
            }
            fun button(label: String) {
                compose.onNodeWithText(label).performScrollTo().performClick()
            }
            fun start(paired: Boolean) {
                compose.runOnIdle {
                    owner.welcome = false
                    checkNotNull(owner.partitions).root.show(Card.Sync)
                }
                button(if (paired) "Add a device" else "Link this device")
                wait(if (paired) LinkStep.LINKED else LinkStep.ENTER)
            }
            fun typeCode(digits: String) {
                compose.onNodeWithContentDescription("Verification digits").performTextInput(digits)
                button("Approve")
            }
            waitForCore { owner.partitions != null && !owner.busy }
            val local = checkNotNull(owner.partitions).root.core
            val note = local.openUrl("", "https://private.test/")
            withPersonalRelay(screen.get().cacheDir) { secret ->
                start(false)
                compose.onNode(isDialog()).saveScreen("link-code")
                val activity = screen.get()
                val shadow = org.robolectric.Shadows.shadowOf(activity)
                assertNull(shadow.lastRequestedPermission)
                compose.onNodeWithText("Scan code").performClick()
                compose.runOnIdle {
                    val request = checkNotNull(shadow.lastRequestedPermission)
                    assertArrayEquals(
                        arrayOf(android.Manifest.permission.CAMERA),
                        request.requestedPermissions,
                    )
                    @Suppress("DEPRECATION") // Deliver the permission callback Android sends.
                    activity.onRequestPermissionsResult(
                        request.requestCode,
                        request.requestedPermissions,
                        intArrayOf(android.content.pm.PackageManager.PERMISSION_DENIED),
                    )
                }
                compose
                    .onNodeWithText("Camera access is off. You can paste the code.")
                    .assertIsDisplayed()
                compose
                    .onNodeWithContentDescription("Setup, link or recovery code")
                    .performTextInput(secret)
                button("Review code")
                wait(LinkStep.FIRST)
                compose.onNode(isDialog()).saveScreen("link-first")
                button("Start sync")
                wait(null)
                val trusted = checkNotNull(owner.partitions).root.core
                waitForCore { trusted.sidebar().connected }
                start(true)
                button("Create link code")
                wait(LinkStep.SHARE)
                compose.onNodeWithContentDescription("Private link code").assertIsDisplayed()
                button("Copy link code")
                val clipboard =
                    screen.get().getSystemService(android.content.ClipboardManager::class.java)!!
                val clip = checkNotNull(clipboard.primaryClip)
                assertTrue(
                    clip.description.extras!!.getBoolean(
                        android.content.ClipDescription.EXTRA_IS_SENSITIVE
                    )
                )
                val code = clip.getItemAt(0).text.toString()
                clipboard.clearPrimaryClip()
                verifyScannable(trusted.deviceLinkQr(checkNotNull(owner.link).id), code)
                app.mellownext.core.Session.openBrowser(temp.path, testStore()).use { second ->
                    second.changeLink("", LinkCommand.REVIEW, code)
                    val review = second.deviceLink()
                    assertEquals(LinkStep.REVIEW, review.step)
                    second.changeLink(review.id, LinkCommand.NEXT, "")
                    val verify = second.deviceLink()
                    assertEquals(LinkStep.VERIFY, verify.step)
                    val digits = second.deviceLinkText(verify.id)
                    compose.onNodeWithText("Check for request").assertExists()
                    screen.pause()
                    compose.mainClock.advanceTimeBy(6000)
                    assertEquals(LinkStep.SHARE, owner.link?.step)
                    assertFalse(owner.busy)
                    screen.resume()
                    compose.waitForIdle()
                    compose.mainClock.advanceTimeBy(6000)
                    wait(LinkStep.APPROVE)
                    screen.recreate()
                    wait(LinkStep.APPROVE)
                    typeCode(if (digits == "11111111") "00000000" else "11111111")
                    waitForCore { !owner.busy && owner.linkError != null }
                    assertEquals(LinkStep.APPROVE, owner.link?.step)
                    compose.onNode(isDialog()).saveScreen("link-approve")
                    typeCode(digits)
                    wait(LinkStep.SENT)
                    checkNotNull(second.changeLink(verify.id, LinkCommand.NEXT, "")).use { peer ->
                        compose.onNodeWithText("Check connection").assertExists()
                        compose.mainClock.advanceTimeBy(6000)
                        wait(null)
                        waitForCore { peer.sidebar().connected }
                        val a = trusted.openUrl("", "https://one.test/")
                        val b = peer.openUrl("", "https://two.test/")
                        val expected = setOf(a.id, b.id)
                        waitForCore {
                            trusted.sidebar().rows.map { it.id }.toSet() == expected &&
                                peer.sidebar().rows.map { it.id }.toSet() == expected
                        }
                        assertFalse(expected.contains(note.id))
                        assertTrue(checkNotNull(owner.partitions).root.tabs.isEmpty())
                        fun switch(local: Boolean, checkUpload: Boolean = false) {
                            compose.runOnIdle {
                                checkNotNull(owner.partitions).root.show(Card.Sync)
                            }
                            val contact =
                                compose.onNodeWithText("Server responded", substring = true)
                            if (checkUpload) {
                                contact.assertExists()
                                compose
                                    .onNodeWithText("Last upload", substring = true)
                                    .assertExists()
                                compose.onRoot().saveScreen("sync-health")
                            } else if (!local) contact.assertDoesNotExist()
                            val label = if (local) "local tabs" else "synced tabs"
                            button("Switch to $label")
                            compose.onRoot().saveScreen("switch-profile")
                            button("Use $label")
                            compose.runOnIdle { assertNull(owner.partitions?.root?.sheet?.card) }
                            waitForCore { !owner.busy }
                            assertNull(owner.failure)
                            assertEquals(!local, owner.partitions?.root?.side?.paired)
                            assertSame(
                                (screen.get().application as LabApplication).profiles.open(),
                                owner.partitions?.root?.core,
                            )
                        }
                        switch(true, checkUpload = true)
                        val home = checkNotNull(owner.partitions).root
                        assertFalse(home.core.hasTrial())
                        assertEquals(note.id, home.side.rows.single().id)
                        compose.runOnIdle {
                            home.mutate { openUrl("", "https://local-only.test/") }
                            owner.switchProfile()
                        }
                        waitForCore { !owner.busy && owner.partitions?.root?.side?.paired == true }
                        assertEquals(
                            expected,
                            checkNotNull(owner.partitions).root.side.rows.map { it.id }.toSet(),
                        )
                        switch(true)
                        assertTrue(
                            checkNotNull(owner.partitions).root.side.rows.any {
                                it.url == "https://local-only.test/"
                            }
                        )
                        switch(false)
                        assertEquals(expected, peer.sidebar().rows.map { it.id }.toSet())
                        val synced = checkNotNull(owner.partitions).root
                        val flow = synced.localCopy
                        fun chooseLocal() {
                            compose.runOnIdle { synced.show(Card.Sync) }
                            button("Copy local tabs")
                            waitForCore { flow.choices != null || !flow.showing }
                            val choices =
                                checkNotNull(flow.choices) {
                                    synced.message ?: "Missing local tabs"
                                }
                            button(choices.groups.single().name)
                            waitForCore { flow.review != null }
                            compose.onNodeWithText("https://private.test/").assertIsDisplayed()
                            compose.onNodeWithText("https://local-only.test/").assertIsDisplayed()
                        }
                        chooseLocal()
                        val ticket = checkNotNull(flow.review).ticket
                        compose.onNode(isDialog()).saveScreen("local-tabs")
                        compose.onNodeWithContentDescription("Dismiss").performClick()
                        assertNull(flow.review)
                        assertTrue(runCatching { synced.core.confirmLocalTabs(ticket) }.isFailure)
                        assertEquals(1, peer.sidebar().spaces.size)
                        chooseLocal()
                        compose.onNodeWithText("Back").performClick()
                        waitForCore { flow.choices != null }
                        button(checkNotNull(flow.choices).groups.single().name)
                        waitForCore { flow.review != null }
                        screen.recreate()
                        compose.waitForIdle()
                        compose.onNodeWithText("https://private.test/").assertIsDisplayed()
                        compose.onNodeWithText("Copy to sync").performClick()
                        waitForCore { !flow.showing && peer.sidebar().spaces.size == 2 }
                        val received = peer.workspace(synced.side.spaceId)
                        assertEquals(
                            setOf("https://private.test/", "https://local-only.test/"),
                            received.rows.map { it.url }.toSet(),
                        )
                        assertTrue(synced.tabs.isEmpty())
                        assertTrue(synced.selected.isEmpty())
                        compose.runOnIdle { synced.show(Card.Sync) }
                        button("Copy local tabs")
                        waitForCore { flow.choices != null }
                        compose.onNodeWithText("No new local tabs or folders").assertIsDisplayed()
                        compose.onNodeWithContentDescription("Dismiss").performClick()
                        compose.runOnIdle { checkNotNull(owner.partitions).root.show(Card.Sync) }
                        button("Linked devices")
                        waitForCore { !owner.busy && owner.devices?.size == 2 }
                        compose.onNode(isDialog()).saveScreen("devices")
                        compose.onNodeWithText("This device").assertIsDisplayed()
                        button("Remove")
                        button("Cancel")
                        assertEquals(2, peer.linkedDevices().size)
                        button("Remove")
                        compose.onNode(isDialog()).saveScreen("remove-device")
                        button("Remove device")
                        waitForCore { !owner.busy && owner.devices?.size == 1 }
                        assertNull(owner.deviceError)
                        waitForCore { peer.sidebar().status == "Access revoked" }
                        compose.onNodeWithContentDescription("Close").performClick()
                        assertNull(owner.devices)
                        compose.runOnIdle { checkNotNull(owner.partitions).root.show(Card.Sync) }
                        button("Recovery code")
                        wait(LinkStep.BEFORE_BACKUP)
                        assertTrue(
                            checkNotNull(owner.partitions).root.core.linkedDevices().none {
                                it.recovery
                            }
                        )
                        compose.onNode(isDialog()).saveScreen("before-recovery")
                        button("Create recovery code")
                        wait(LinkStep.BACKUP_CODE)
                        compose
                            .onNodeWithContentDescription("Private recovery code")
                            .assertIsDisplayed()
                        button("Copy recovery code")
                        val copied = checkNotNull(clipboard.primaryClip)
                        val backup = copied.getItemAt(0).text.toString()
                        assertTrue(backup.startsWith("mellow-recovery-v1:"))
                        clipboard.clearPrimaryClip()
                        verifyScannable(
                            checkNotNull(owner.partitions)
                                .root
                                .core
                                .deviceLinkQr(checkNotNull(owner.link).id),
                            backup,
                        )
                        button("Done")
                        wait(null)
                        val spare = java.io.File(temp, "spare")
                        app.mellownext.core.Session.openBrowser(spare.path, testStore()).use {
                            unpaired ->
                            unpaired.changeLink("", LinkCommand.REVIEW, backup)
                            val stage = unpaired.deviceLink()
                            assertEquals(LinkStep.RESTORE, stage.step)
                            checkNotNull(unpaired.changeLink(stage.id, LinkCommand.NEXT, "")).use {
                                recovered ->
                                waitForCore {
                                    recovered.sidebar().rows.map { it.id }.toSet() == expected
                                }
                                assertTrue(recovered.linkedDevices().none { it.recovery })
                            }
                        }
                        peer.lock()
                    }
                }
            }
        } finally {
            screen.pause().stop().destroy()
            temp.deleteRecursively()
        }
    }

    @Test
    fun startupUsesSeparateStorage() {
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            val app = screen.get().application as LabApplication
            val core = app.profiles.open()
            assertNotSame(core, app.session())
            val starter = if (core.hasTrial()) "Join test" else "Search or enter an address"
            compose.waitUntil(10000) {
                compose.onAllNodesWithText(starter).fetchSemanticsNodes().isNotEmpty()
            }
            if (core.hasTrial()) {
                compose.onRoot().saveScreen("enroll")
                compose.onNodeWithText("Use only on this device").performClick()
            }
            compose.onNodeWithContentDescription("Show sidebar").assertIsDisplayed()
            compose.onNodeWithContentDescription("Show sidebar").performClick()
            compose.onNodeWithContentDescription("New folder").performClick()
            compose.onNode(hasSetTextAction()).performTextInput("A local folder")
            compose.onNode(hasSetTextAction()).performImeAction()
            waitForCore { core.sidebar().rows.any { it.title == "A local folder" } }
            screen.pause().stop()
            screen.restart().start().resume().visible()
            compose.onNodeWithText("A local folder").assertIsDisplayed()
            assertTrue(app.session().sidebar().rows.isEmpty())
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun isolatedFoldersStayInTheirSpaceAcrossHideAndResume() {
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            val app = screen.get().application as LabApplication
            val core = app.profiles.open()
            fun waitFor(label: String) {
                compose.waitUntil(10000) {
                    compose.onAllNodesWithText(label).fetchSemanticsNodes().isNotEmpty()
                }
            }
            fun reveal() {
                compose.waitUntil(7500) {
                    compose
                        .onAllNodesWithContentDescription("Show sidebar")
                        .fetchSemanticsNodes()
                        .isNotEmpty()
                }
                compose.onNodeWithContentDescription("Show sidebar").performClick()
            }
            fun create(title: String) {
                compose.onNode(hasSetTextAction()).performTextInput(title)
                compose.onNode(hasSetTextAction()).performImeAction()
            }
            if (core.hasTrial()) {
                waitFor("Join test")
                compose.onNodeWithText("Use only on this device").performClick()
            }
            reveal()
            val name = core.sidebar().spaceName
            compose.onNodeWithText(name).performClick()
            compose.onNodeWithText("New isolated Space").performScrollTo().performClick()
            compose.onNodeWithText("Set password…").assertIsDisplayed()
            create("Private office")
            waitForCore {
                core.isolatedSpaces().singleOrNull()?.label == "Private office"
            }
            reveal()
            compose.onNodeWithContentDescription("New folder").performClick()
            create("Receipts")
            waitFor("Receipts")
            val isolated = screen.get().owner.partitions?.current
            assertNotNull(isolated?.partition)
            screen.recreate()
            waitFor("Receipts")
            assertSame(isolated, screen.get().owner.partitions?.current)
            compose.onNodeWithText("Private office").performClick()
            compose.onRoot().saveScreen("isolated")
            compose.onNodeWithText("Back to Spaces").performClick()
            reveal()
            compose.onNodeWithText("Receipts").assertDoesNotExist()
            assertTrue(core.sidebar().rows.isEmpty())
            compose.onNodeWithContentDescription("Mellow Next menu").performClick()
            compose.onNodeWithText("Hide session").performScrollTo().performClick()
            compose.onNodeWithText("Hide session").performClick()
            waitForCore { core.sidebar().locked }
            assertTrue(core.isolatedSpaces().isEmpty())
            compose.onNodeWithText("Show session").performClick()
            waitForCore { !core.sidebar().locked }
            if (compose.onAllNodesWithText(name).fetchSemanticsNodes().isEmpty()) reveal()
            compose.onNodeWithText(name).performClick()
            val label = core.isolatedSpaces().single().label
            compose.onNodeWithText(label).performClick()
            reveal()
            waitFor("Receipts")
            assertTrue(core.sidebar().rows.isEmpty())
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun aDocumentProviderReturnsOnlyASnapshotToReview() {
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            val activity = screen.get()
            val core = (activity.application as LabApplication).profiles.open()
            val starter = if (core.hasTrial()) "Join test" else "Search or enter an address"
            compose.waitUntil(10000) {
                compose.onAllNodesWithText(starter).fetchSemanticsNodes().isNotEmpty()
            }
            if (core.hasTrial()) compose.onNodeWithText("Use only on this device").performClick()
            compose.onNodeWithContentDescription("Show sidebar").performClick()
            compose.onNodeWithContentDescription("Mellow Next menu").performClick()
            compose.onNodeWithText("Settings").performClick()
            compose.onNodeWithText("Import from Zen…").performScrollTo().performClick()
            val shadow = org.robolectric.Shadows.shadowOf(activity)
            val intent = shadow.nextStartedActivityForResult.intent
            assertEquals(android.content.Intent.ACTION_OPEN_DOCUMENT, intent.action)
            val uri = android.net.Uri.parse("content://test.mellownext/zen-file")
            org.robolectric.Shadows.shadowOf(activity.contentResolver)
                .registerInputStream(uri, zenSource.byteInputStream())
            compose.runOnIdle {
                shadow.receiveResult(
                    intent,
                    android.app.Activity.RESULT_OK,
                    android.content.Intent().setData(uri),
                )
            }
            compose.waitUntil(10000) {
                compose.onAllNodesWithText("Pinned").fetchSemanticsNodes().isNotEmpty()
            }
            assertTrue(core.sidebar().essentials.isEmpty())
            compose.onNodeWithText("Import").performClick()
            waitForCore { core.sidebar().essentials.isNotEmpty() }
            assertEquals("https://lake.test/", core.sidebar().essentials.single().url)
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun leavingHomeWithUnsavedEditsBackgroundsTheTask() {
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            val activity = screen.get()
            val shadow = org.robolectric.Shadows.shadowOf(activity)
            val holder = activity.owner
            waitForCore { holder.partitions != null }
            val state = checkNotNull(holder.partitions).root
            val driver = RetainedSurface()
            val url = "https://lake.test/notes"
            val id = state.core.openUrl("", url).id
            compose.runOnIdle {
                holder.welcome = false
                state.observe()
                state.select(id)
                requireNotNull(state.current).apply {
                    this.driver = driver
                    started()
                    committed(url, true)
                    finished(true)
                    userInput()
                }
            }
            compose.waitForIdle()
            compose.runOnIdle { activity.onBackPressedDispatcher.onBackPressed() }
            compose.waitForIdle()
            assertTrue(state.selected.isEmpty())
            assertFalse(shadow.isTaskMovedToBack)
            compose.runOnIdle { activity.onBackPressedDispatcher.onBackPressed() }
            compose.waitForIdle()
            assertTrue(shadow.isTaskMovedToBack)
            assertFalse(activity.isFinishing)
            screen.pause().stop()
            screen.restart().start().resume().visible()
            compose.runOnIdle { state.select(id) }
            assertSame(driver, state.current?.driver)
            assertTrue(state.current?.edited == true)
            assertFalse(driver.closed)
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun keepingAPreviewWhileStillResumedReturnsVideoToItsTab() {
        val app = org.robolectric.RuntimeEnvironment.getApplication() as LabApplication
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        val driver = RetainedSurface()
        var exits = 0
        try {
            val owner = screen.get().owner
            waitForCore { owner.partitions != null && !owner.busy }
            val state = requireNotNull(owner.partitions).root
            compose.runOnIdle {
                owner.welcome = false
                val visit = state.core.openUrl("", "https://lake.test/film")
                state.observe()
                state.select(visit.id)
                val page = requireNotNull(state.current)
                page.driver = driver
                page.committed(visit.url, true)
                page.finished(true)
            }
            val page = requireNotNull(state.current)
            compose.runOnIdle {
                page.presentFullscreen(driver, null) { exits++ }
                assertNotNull(state.fullscreen)
            }
            compose.runOnIdle {
                app.offered.offer(requireNotNull(webAddress("https://ridge.test/")))
            }
            compose.onNodeWithText("Keep in a Space").assertIsDisplayed()
            compose.runOnIdle {
                assertNull(state.fullscreen)
                assertFalse(page.focused)
                assertSame(page, state.current)
                assertEquals(1, exits)
                app.offered.clear()
            }
            compose.runOnIdle {
                assertTrue(page.focused)
                assertEquals(1, driver.attached)
                assertEquals(0, driver.released)
            }
        } finally {
            app.offered.clear()
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun replacingTheActivityKeepsLiveAndRecoveredPages() {
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        fun owner() = screen.get().owner
        val holder = owner()
        val driver = RetainedSurface()
        lateinit var draft: MobileTab
        try {
            waitForCore { holder.partitions != null }
            val spaces = checkNotNull(holder.partitions)
            val state = spaces.root
            val url = "https://lake.test/notes"
            val next = "https://lake.test/notes?section=2"
            compose.runOnIdle {
                holder.welcome = false
                val visit = state.core.openUrl("", url)
                state.observe()
                state.select(visit.id)
                draft = requireNotNull(state.current)
                draft.driver = driver
                draft.started()
                draft.committed(url, true)
                draft.finished(true)
                draft.userInput()
                draft.committed(next, true, sameDocument = true)
                draft.finished(true)
            }
            waitForCore { state.core.recent().firstOrNull()?.url == next }
            compose.waitForIdle()
            val old = screen.get()
            screen.recreate()
            compose.waitForIdle()
            assertNotSame(old, screen.get())
            assertSame(holder, owner())
            assertSame(spaces, owner().partitions)
            assertSame(draft, state.current)
            assertTrue(draft.alive && draft.edited && state.foreground)
            assertFalse(driver.closed)
            assertTrue(driver.attached >= 2)
            assertTrue(driver.released > 0)

            // Simulate an accepted close from another client, then a theme change.
            state.core.closeTab(draft.id)
            compose.runOnIdle { state.observe() }
            assertTrue(draft.recovered)
            val night = android.content.res.Configuration(screen.get().resources.configuration)
            night.uiMode =
                (night.uiMode and android.content.res.Configuration.UI_MODE_NIGHT_MASK.inv()) or
                    android.content.res.Configuration.UI_MODE_NIGHT_YES
            screen.configurationChange(night)
            compose.waitForIdle()
            assertSame(draft, owner().partitions?.current?.current)
            assertTrue(draft.alive && draft.edited && draft.recovered)
            assertTrue(state.core.sidebar().rows.isEmpty())
            assertEquals(1, state.recovered.size)
        } finally {
            screen.pause().stop().destroy()
        }
        assertFalse(draft.alive)
        assertTrue(driver.closed)
        assertNull(holder.partitions)
    }

    private class RetainedSurface : NativePage {
        var attached = 0
        var released = 0
        var closed = false

        override fun attach(context: android.content.Context) =
            android.view.View(context).also { attached++ }

        override fun release(view: android.view.View) {
            released++
        }

        override fun close() {
            closed = true
        }

        override fun present(visible: Boolean, focused: Boolean) = Unit

        override fun back() = Unit

        override fun forward() = Unit

        override fun stop() = Unit

        override fun go(url: String) = Unit

        override fun reload() = Unit

        override fun find(text: String, backward: Boolean) = Unit
    }

    @Test
    fun invitationHasAnExplicitLocalChoice() {
        val screen =
            Robolectric.buildActivity(androidx.activity.ComponentActivity::class.java).setup()
        try {
            var local = false
            screen.get().setContent {
                MellowTheme("Mist") {
                    WelcomeScreen(true, false, false, { fail() }, { local = true }, {})
                }
            }
            compose.onRoot().saveScreen("invite")
            compose.onNodeWithText("Use only on this device").performClick()
            assertTrue(local)
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun twoFileZenPickRejectsInvalidSelectionsBeforeOpeningAndImportsBothWithoutDuplicates() {
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            val activity = screen.get()
            val core = (activity.application as LabApplication).profiles.open()
            val starter = if (core.hasTrial()) "Join test" else "Search or enter an address"
            compose.waitUntil(10000) {
                compose.onAllNodesWithText(starter).fetchSemanticsNodes().isNotEmpty()
            }
            if (core.hasTrial()) compose.onNodeWithText("Use only on this device").performClick()
            val shadow = org.robolectric.Shadows.shadowOf(activity)
            val resolver = org.robolectric.Shadows.shadowOf(activity.contentResolver)

            compose.onNodeWithContentDescription("Show sidebar").performClick()

            fun launchZenPicker(): android.content.Intent {
                compose.onNodeWithContentDescription("Mellow Next menu").performClick()
                compose.onNodeWithText("Settings").performClick()
                compose.onNodeWithText("Import from Zen…").performScrollTo().performClick()
                return shadow.nextStartedActivityForResult.intent
            }

            val firstUri = android.net.Uri.parse("content://test.mellownext/zen-sidebar")
            val secondUri = android.net.Uri.parse("content://test.mellownext/zen-open")
            val thirdUri = android.net.Uri.parse("content://test.mellownext/zen-third")
            val unopenable =
                object : java.io.InputStream() {
                    override fun read(): Int = error("Invalid selection must never be opened")
                }
            resolver.registerInputStream(firstUri, unopenable)
            resolver.registerInputStream(secondUri, unopenable)
            resolver.registerInputStream(thirdUri, unopenable)

            // Reject >2 files before opening any stream.
            val intent1 = launchZenPicker()
            assertEquals(android.content.Intent.ACTION_OPEN_DOCUMENT, intent1.action)
            assertTrue(intent1.getBooleanExtra(android.content.Intent.EXTRA_ALLOW_MULTIPLE, false))
            val tooMany =
                android.content.Intent().apply {
                    clipData =
                        android.content.ClipData.newRawUri("zen", firstUri).apply {
                            addItem(android.content.ClipData.Item(secondUri))
                            addItem(android.content.ClipData.Item(thirdUri))
                        }
                }
            compose.runOnIdle {
                shadow.receiveResult(intent1, android.app.Activity.RESULT_OK, tooMany)
            }
            compose.waitUntil(10000) {
                compose.onAllNodesWithText(ZEN_TOO_MANY_MESSAGE).fetchSemanticsNodes().isNotEmpty()
            }
            assertNull(activity.owner.partitions?.root?.imports?.report)

            // Reject non-content URI before opening.
            val intent2 = launchZenPicker()
            compose.runOnIdle {
                shadow.receiveResult(
                    intent2,
                    android.app.Activity.RESULT_OK,
                    android.content.Intent().setData(android.net.Uri.parse("file:///tmp/zen.json")),
                )
            }
            compose.waitUntil(10000) {
                compose.onAllNodesWithText(ZEN_READ_FALLBACK).fetchSemanticsNodes().isNotEmpty()
            }
            assertNull(activity.owner.partitions?.root?.imports?.report)

            // Two valid files in reverse order succeed and deduplicate overlapping tabs.
            resolver.registerInputStream(firstUri, zenSource.byteInputStream())
            resolver.registerInputStream(secondUri, zenOpenTabs.byteInputStream())
            val intent3 = launchZenPicker()
            val pair =
                android.content.Intent().apply {
                    clipData =
                        android.content.ClipData.newRawUri("zen", secondUri).apply {
                            addItem(android.content.ClipData.Item(firstUri))
                        }
                }
            compose.runOnIdle {
                shadow.receiveResult(intent3, android.app.Activity.RESULT_OK, pair)
            }
            compose.waitUntil(10000) {
                compose
                    .onAllNodesWithText("Session file · 1 new · ", substring = true)
                    .fetchSemanticsNodes()
                    .isNotEmpty()
            }
            compose.onNodeWithText("Add open tabs…").assertDoesNotExist()
            assertTrue(core.sidebar().essentials.isEmpty())
            compose.onNodeWithText("Import").performClick()
            waitForCore {
                activity.owner.partitions?.root?.side?.spaceName == "Travel journal" &&
                    activity.owner.partitions?.root?.side?.rows?.size == 2
            }
            val importedUrls =
                requireNotNull(activity.owner.partitions)
                    .root
                    .side
                    .rows
                    .filter { !it.folder }
                    .map { it.url }
            assertEquals(listOf("https://ridge.test/", "https://valley.test/"), importedUrls)
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun delayedSessionFileCannotReplaceTheNextImportReview() {
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            val activity = screen.get()
            val core = (activity.application as LabApplication).profiles.open()
            val starter = if (core.hasTrial()) "Join test" else "Search or enter an address"
            compose.waitUntil(10000) {
                compose.onAllNodesWithText(starter).fetchSemanticsNodes().isNotEmpty()
            }
            if (core.hasTrial()) compose.onNodeWithText("Use only on this device").performClick()
            waitForCore { activity.owner.partitions != null }
            val state = requireNotNull(activity.owner.partitions).root
            val shadow = org.robolectric.Shadows.shadowOf(activity)
            val resolver = org.robolectric.Shadows.shadowOf(activity.contentResolver)
            val snapshot = android.net.Uri.parse("content://test.mellownext/sidebar")
            val session = android.net.Uri.parse("content://test.mellownext/late-file")
            val stale = zenOpenTabs.byteInputStream()
            resolver.registerInputStream(snapshot, zenSource.byteInputStream())
            resolver.registerInputStream(session, stale)

            fun review() = compose.runOnIdle {
                state.dismiss()
                kotlinx.coroutines.runBlocking {
                    state.imports.review(snapshot) { zenSource.byteInputStream() }
                }
                requireNotNull(state.imports.report).ticket
            }

            val first = review()
            compose.onNodeWithText("Add open tabs…").performScrollTo().performClick()
            val intent = shadow.nextStartedActivityForResult.intent
            val replacement = review()
            assertTrue(first != replacement)
            compose.runOnIdle {
                shadow.receiveResult(
                    intent,
                    android.app.Activity.RESULT_OK,
                    android.content.Intent().setData(session),
                )
            }
            compose.waitForIdle()
            waitForCore { !state.imports.adding }
            assertEquals(replacement, state.imports.report?.ticket)
            assertEquals(zenOpenTabs.toByteArray().size, stale.available())
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun addOpenTabsPreservesChoiceOnCancelAndFailureThenImportsWithNewTicket() {
        val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
        try {
            val activity = screen.get()
            val core = (activity.application as LabApplication).profiles.open()
            val starter = if (core.hasTrial()) "Join test" else "Search or enter an address"
            compose.waitUntil(10000) {
                compose.onAllNodesWithText(starter).fetchSemanticsNodes().isNotEmpty()
            }
            if (core.hasTrial()) compose.onNodeWithText("Use only on this device").performClick()
            val shadow = org.robolectric.Shadows.shadowOf(activity)
            val resolver = org.robolectric.Shadows.shadowOf(activity.contentResolver)
            val sidebarUri = android.net.Uri.parse("content://test.mellownext/zen-main")
            val mismatchUri = android.net.Uri.parse("content://test.mellownext/zen-wrong")
            val openUri = android.net.Uri.parse("content://test.mellownext/zen-open")
            resolver.registerInputStream(sidebarUri, zenSource.byteInputStream())

            compose.onNodeWithContentDescription("Show sidebar").performClick()
            compose.onNodeWithContentDescription("Mellow Next menu").performClick()
            compose.onNodeWithText("Settings").performClick()
            compose.onNodeWithText("Import from Zen…").performScrollTo().performClick()
            val initialIntent = shadow.nextStartedActivityForResult.intent
            compose.runOnIdle {
                shadow.receiveResult(
                    initialIntent,
                    android.app.Activity.RESULT_OK,
                    android.content.Intent().setData(sidebarUri),
                )
            }
            compose.waitUntil(10000) {
                compose.onAllNodesWithText("Add open tabs…").fetchSemanticsNodes().isNotEmpty()
            }
            val originalTicket =
                requireNotNull(activity.owner.partitions?.root?.imports?.report).ticket
            compose.onNodeWithText("Current").performScrollTo().performClick()
            compose.onNode(hasText("Current") and isSelected()).assertExists()

            // Cancel picking the second file: preserves radio choice and ticket.
            compose.onNodeWithText("Add open tabs…").performScrollTo().performClick()
            val cancelIntent = shadow.nextStartedActivityForResult.intent
            assertEquals(android.content.Intent.ACTION_OPEN_DOCUMENT, cancelIntent.action)
            assertFalse(
                cancelIntent.getBooleanExtra(android.content.Intent.EXTRA_ALLOW_MULTIPLE, false)
            )
            compose.runOnIdle {
                shadow.receiveResult(cancelIntent, android.app.Activity.RESULT_CANCELED, null)
            }
            compose.waitForIdle()
            assertEquals(
                originalTicket,
                activity.owner.partitions?.root?.imports?.report?.ticket,
            )
            compose.onNode(hasText("Current") and isSelected()).assertExists()

            // Mismatched second file: preserves radio choice and ticket.
            resolver.registerInputStream(sidebarUri, zenSource.byteInputStream())
            resolver.registerInputStream(mismatchUri, zenSource.byteInputStream())
            compose.onNodeWithText("Add open tabs…").performScrollTo().performClick()
            val failIntent = shadow.nextStartedActivityForResult.intent
            compose.runOnIdle {
                shadow.receiveResult(
                    failIntent,
                    android.app.Activity.RESULT_OK,
                    android.content.Intent().setData(mismatchUri),
                )
            }
            compose.waitUntil(10000) {
                compose.onAllNodesWithText(ZEN_MISMATCH_MESSAGE).fetchSemanticsNodes().isNotEmpty()
            }
            assertEquals(
                originalTicket,
                activity.owner.partitions?.root?.imports?.report?.ticket,
            )
            compose.onNode(hasText("Current") and isSelected()).assertExists()

            // Valid second file: replaces ticket, shows open tabs summary, hides Add open tabs….
            resolver.registerInputStream(sidebarUri, zenSource.byteInputStream())
            resolver.registerInputStream(openUri, zenOpenTabs.byteInputStream())
            compose.onNodeWithText("Add open tabs…").performScrollTo().performClick()
            val addIntent = shadow.nextStartedActivityForResult.intent
            compose.runOnIdle {
                shadow.receiveResult(
                    addIntent,
                    android.app.Activity.RESULT_OK,
                    android.content.Intent().setData(openUri),
                )
            }
            compose.waitUntil(10000) {
                compose
                    .onAllNodesWithText("Session file · 1 new · ", substring = true)
                    .fetchSemanticsNodes()
                    .isNotEmpty()
            }
            val nextTicket = requireNotNull(activity.owner.partitions?.root?.imports?.report).ticket
            assertNotEquals(originalTicket, nextTicket)
            compose.onNode(hasText("Current") and isSelected()).assertExists()
            compose.onNodeWithText("Add open tabs…").assertDoesNotExist()
            compose.onNodeWithText("Import").performClick()
            waitForCore {
                activity.owner.partitions?.root?.side?.spaceName == "Travel journal" &&
                    activity.owner.partitions?.root?.side?.rows?.size == 2
            }
            assertEquals(
                listOf("https://ridge.test/", "https://valley.test/"),
                requireNotNull(activity.owner.partitions)
                    .root
                    .side
                    .rows
                    .filter { !it.folder }
                    .map { it.url },
            )
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    @Config(qualifiers = "w840dp-h880dp-mdpi")
    fun foldDockedSidebarTimingRespectsOverlaysPauseAndNonSelectedOrdinaryTabs() =
        withReviewPeers { phone, peer ->
            val selectedTab = peer.openUrl("", "https://ferry.test/selected")
            val backgroundTab = peer.openUrl("", "https://ferry.test/background")
            waitForCore {
                phone.sidebar().rows.map { it.id }.toSet() ==
                    setOf(selectedTab.id, backgroundTab.id)
            }
            peer.setSidebarCheck(true)
            waitForCore { peer.sidebarMark(peer.sidebar().sequence) != null }
            val app = org.robolectric.RuntimeEnvironment.getApplication() as LabApplication
            val screen = Robolectric.buildActivity(BrowserActivity::class.java).setup()
            try {
                val owner = screen.get().owner
                waitForCore { owner.partitions != null && !owner.busy }
                val state = checkNotNull(owner.partitions).root
                val driver = RetainedSurface()
                screen.windowFocusChanged(true)
                compose.runOnIdle {
                    owner.welcome = false
                    state.message = null
                    state.observe()
                    state.select(selectedTab.id)
                    requireNotNull(state.current).apply {
                        this.driver = driver
                        committed(selectedTab.url, true)
                        finished(true)
                    }
                }
                fun drawAll() {
                    compose.waitForIdle()
                    val roots = compose.onAllNodes(isRoot()).fetchSemanticsNodes().size
                    repeat(roots) { index -> compose.onAllNodes(isRoot())[index].captureToImage() }
                    compose.mainClock.advanceTimeBy(80)
                }
                fun renameBackground(title: String, waitForUi: Boolean = true) {
                    peer.perform(Action.RENAME, backgroundTab.id, title)
                    waitForCore {
                        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper())
                            .idleFor(java.time.Duration.ofMillis(20))
                        val coreUpdated =
                            phone.sidebar().rows.any {
                                it.id == backgroundTab.id && it.title == title
                            }
                        val uiUpdated =
                            !waitForUi ||
                                state.side.rows.any {
                                    it.id == backgroundTab.id && it.title == title
                                }
                        coreUpdated && uiUpdated
                    }
                    assertEquals(0uL, phone.sidebar().pending)
                    assertFalse(backgroundTab.id in state.tabs)
                }
                fun replied() = peer.sidebarCheck()?.result?.contains("1 of 1 replied") == true
                fun checkWithheld() {
                    waitForCore { peer.sidebarCheck()?.result?.contains("0 of 1 replied") == true }
                    val revision = phone.sidebar().sequence
                    assertNotNull(phone.sidebarMark(revision)?.ticket)
                }

                fun waitForReveal(title: String, reveal: () -> Unit) {
                    renameBackground(title)
                    drawAll()
                    checkWithheld()
                    reveal()
                    drawAll()
                    waitForCore { replied() }
                }

                compose.waitForIdle()
                assertTrue(state.wide && state.docked)
                compose.runOnIdle { state.watchSidebar(true) }
                waitForCore { phone.sidebarMark(state.side.sequence) != null }
                renameBackground("Dock visible")
                drawAll()
                waitForCore { replied() }

                // The Activity can cover the sidebar without ever pausing.
                compose.runOnIdle {
                    app.offered.offer(requireNotNull(webAddress("https://ridge.test/")))
                }
                compose.onNodeWithText("Keep in a Space").assertIsDisplayed()
                waitForReveal("Covered by keep dialog") {
                    compose.runOnIdle { app.offered.clear() }
                }

                compose.runOnIdle { owner.failure = "Test alert" }
                compose.onNodeWithText("Test alert").assertIsDisplayed()
                waitForReveal("Behind alert") {
                    compose.runOnIdle { owner.failure = null }
                }

                screen.windowFocusChanged(false)
                waitForReveal("Other window") {
                    screen.windowFocusChanged(true)
                }

                // During resume the window can be shown with its content hidden for two frames.
                val content = screen.get().findViewById<android.view.View>(android.R.id.content)
                compose.runOnIdle { content.alpha = 0f }
                waitForReveal("Still hidden") {
                    compose.runOnIdle { content.alpha = 1f }
                    compose.mainClock.advanceTimeBy(1100)
                }

                // Hiding the docked Fold sidebar switches to compact mode and withholds replies.
                compose.onNodeWithContentDescription("Hide sidebar").performClick()
                compose.waitForIdle()
                assertFalse(state.docked || state.revealing)
                waitForReveal("Fold hidden") {
                    compose.runOnIdle { state.preferences { it.copy(compact = false) } }
                }

                // Pausing the Activity must withhold replies until foreground resumes.
                screen.pause()
                renameBackground("Paused rename", waitForUi = false)
                compose.runOnIdle {
                    state.observe()
                    assertFalse(state.foreground)
                }
                compose.mainClock.advanceTimeBy(80)
                checkWithheld()
                screen.resume().windowFocusChanged(true)
                compose.runOnIdle { state.observe() }
                drawAll()
                waitForCore { replied() }
                assertEquals(selectedTab.id, state.selected)
                assertFalse(backgroundTab.id in state.tabs)
            } finally {
                app.offered.clear()
                screen.pause().stop().destroy()
            }
        }
}
