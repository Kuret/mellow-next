package app.mellownext.lab

import app.mellownext.core.Action
import app.mellownext.core.DropTarget
import app.mellownext.core.LinkCommand
import app.mellownext.core.LinkStep
import app.mellownext.core.Session
import app.mellownext.core.Sidebar
import app.mellownext.core.address
import app.mellownext.core.buildLabel
import java.io.File
import java.util.concurrent.TimeUnit
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class SessionTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun publicBuildLabelNeedsNoSession() {
        val version = buildLabel()
        assertTrue(version.contains(" · ") && version.length < 64)
    }

    private fun Session.awaitState(check: (Sidebar) -> Boolean): Sidebar {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(12)
        do {
            val state = sidebar()
            if (check(state)) return state
            Thread.sleep(10)
        } while (System.nanoTime() < deadline)
        error("Timed out waiting for the shared sidebar. ${sidebar()}")
    }

    private fun Session.through(seq: ULong): Sidebar = awaitState {
        it.connected && it.sequence == seq && it.pending == 0uL
    }
        .also { assertEquals(0uL, it.conflicts) }

    @Test(timeout = 45000)
    fun realAddressesSpacesAndOfflineTabRecovery() {
        val profiles = File(folder.root, "browser")
        val relay =
            ProcessBuilder(System.getProperty("mellow.lab"), "local", profiles.path, "2")
                .redirectError(ProcessBuilder.Redirect.INHERIT)
                .start()
        fun client(n: Int) =
            Session.open(
                File(folder.root, "browser-$n").path,
                File(profiles, "peer-$n.mellow.json").path,
            )
        try {
            checkNotNull(relay.inputStream.bufferedReader().readLine())
            client(1).use { a ->
                client(2).use { b ->
                    a.through(0u)
                    b.through(0u)
                    val work = a.createSpace("Work")
                    val page = requireNotNull(address("example.test", "DuckDuckGo"))
                    assertFalse(page.search)
                    val first = a.openUrl(work, page.url)
                    val second = a.openUrl(work, "https://docs.example.test/")
                    a.splitTabs(first.id, second.id, false)
                    a.describe(first.id, first.navigationId, "Documentation")
                    a.rememberVisit(first.id, first.navigationId)
                    b.through(5u)
                    b.awaitState { b.historyPage("Documentation", "", 2u).entries.size == 1 }
                    assertEquals(a.recent(), b.recent())
                    assertEquals(page.url, b.recent().single().url)
                    b.setOnline(false)
                    b.awaitState { it.status == "Offline" }
                    val layout = requireNotNull(b.layout(first.id))
                    b.setDivider(
                        layout.gridId,
                        layout.revision,
                        layout.dividers.first().id,
                        60u,
                        true,
                    )
                    val next = a.navigate(first.id, first.navigationId, "https://example.test/next")
                    a.through(6u)
                    b.setOnline(true)
                    a.through(7u)
                    b.through(7u)
                    val view = b.workspace(work)
                    assertEquals("Work", view.spaceName)
                    assertEquals(next.url, view.rows.first().url)
                    assertTrue(view.rows.first().vertical)
                    assertEquals(60u.toUByte(), view.rows.first().firstPercent)
                    assertFalse(b.describe(first.id, first.navigationId, "Old title"))
                    b.closeTab(second.id)
                    a.through(8u)
                    assertNull(a.layout(first.id))
                    val reopened = b.reopen(work)
                    assertNotEquals(second.id, reopened.id)
                    // Reopening the tab also restores its original place in the split.
                    a.through(10u)
                    b.through(10u)
                    val restored = requireNotNull(a.layout(first.id))
                    assertEquals(restored, b.layout(reopened.id))
                    assertEquals(listOf(first.id, reopened.id), restored.panes.map { it.tab })
                    assertTrue(restored.dividers.single().vertical)
                    assertEquals(60u.toUByte(), a.workspace(work).rows.first().firstPercent)
                    b.relocate(reopened.id, DropTarget.ESSENTIALS, "")
                    a.through(11u)
                    b.through(11u)
                    assertNull(a.layout(first.id))
                    assertNull(b.layout(reopened.id))
                    assertEquals(reopened.url, a.sidebar().essentials.single().url)
                    assertEquals(a.workspace(work), b.workspace(work))
                    assertEquals(next.id, a.findTabs(work, "next", 10u).single().id)
                    val compare = a.compareTab(next.id, next.navigationId, "Chromium", false)
                    b.through(12u)
                    val matching = b.workspace(work).rows
                    assertEquals(listOf(next.id, compare.id), matching.map { it.id })
                    assertEquals("Chromium", matching.last().requested)
                    assertEquals(next.url, matching.last().url)
                    assertEquals(a.layout(next.id), b.layout(compare.id))
                    assertEquals(compare, b.currentVisit(compare.id))
                    // Editing, reopening and comparing rows never invent page loads.
                    assertEquals(page.url, b.historyPage("", "", 10u).entries.single().url)
                }
            }
        } finally {
            relay.destroy()
            if (!relay.waitFor(2, TimeUnit.SECONDS)) relay.destroyForcibly().waitFor()
        }
    }

    @Test
    fun mobileErrorsCarryTheSafeCoreMessage() {
        Session.open(folder.newFolder().path, null).use { client ->
            val bad = runCatching { client.reviewZen("invalid".toByteArray()) }.exceptionOrNull()
            assertTrue(bad?.message.orEmpty().contains("zen-sessions.jsonlz4"))
            val empty = runCatching { client.createSpace("") }.exceptionOrNull()
            assertFalse(empty?.message.isNullOrBlank())
        }
    }

    @Test(timeout = 45000)
    fun offlineZenImportReplaysWithoutSharingTheRecoveryCopy() {
        val profiles = File(folder.root, "zen")
        val relay =
            ProcessBuilder(System.getProperty("mellow.lab"), "local", profiles.path, "2")
                .redirectError(ProcessBuilder.Redirect.INHERIT)
                .start()
        fun client(n: Int) =
            Session.open(
                File(folder.root, "import-$n").path,
                File(profiles, "peer-$n.mellow.json").path,
            )
        val tabs =
            (1..72).joinToString(",") { n ->
                """{"zenSyncId":"$n","zenWorkspace":"w","groupId":"f","entries":[{"url":"https://lake.test/$n"}]}"""
            }
        val bytes =
            """{"spaces":[{"uuid":"w","name":"Reading"}],"folders":[{"id":"f","workspaceId":"w","name":"Saved"}],"tabs":[$tabs]}"""
                .toByteArray()
        try {
            checkNotNull(relay.inputStream.bufferedReader().readLine())
            client(1).use { a ->
                client(2).use { b ->
                    a.through(0u)
                    b.through(0u)
                    val outdated = b.reviewZen(bytes)
                    a.setOnline(false)
                    a.awaitState { it.status == "Offline" }
                    val review = a.reviewZen(bytes)
                    assertTrue(review.paired)
                    assertEquals(72u, review.tabs)
                    assertTrue(b.sidebar().rows.isEmpty())
                    val work = a.confirmZen(review.ticket, emptyList())
                    assertEquals(74uL, a.sidebar().pending)
                    assertEquals(1, a.beforeImport("")?.spaces?.size)
                    assertEquals(1, b.sidebar().spaces.size)
                    a.setOnline(true)
                    a.through(74u)
                    b.through(74u)
                    assertEquals(a.workspace(work), b.workspace(work))
                    val rows = b.workspace(work).rows
                    assertEquals(73, rows.size)
                    assertEquals(rows[0].id, rows[72].parentId)
                    assertEquals("https://lake.test/72", rows.last().url)
                    assertNull(b.beforeImport(""))
                    assertTrue(runCatching { b.confirmZen(outdated.ticket, emptyList()) }.isFailure)
                    val same = b.reviewZen(bytes)
                    assertFalse(same.canImport)
                    assertEquals(74u, same.existing)
                    assertTrue(a.recent().isEmpty() && b.recent().isEmpty())
                }
            }
        } finally {
            relay.destroy()
            if (!relay.waitFor(2, TimeUnit.SECONDS)) relay.destroyForcibly().waitFor()
        }
    }

    @Test(timeout = 45000)
    fun personalSyncWithSwift() {
        val swift = System.getProperty("mellow.swiftPeer")
        org.junit.Assume.assumeTrue("Run scripts/test-interop.sh with Swift", swift != null)
        withPersonalRelay(folder.root) { code -> swiftRoundTrip(checkNotNull(swift), code, null) }
    }

    @Test(timeout = 60000)
    fun directServerChangeWithSwift() {
        val swift = System.getProperty("mellow.swiftPeer")
        org.junit.Assume.assumeTrue(
            "Run scripts/test-interop.sh with Swift on Linux",
            swift != null && System.getProperty("os.name") == "Linux",
        )
        withDirectRelay(folder.root) { code, renew ->
            swiftRoundTrip(checkNotNull(swift), code, renew)
        }
    }

    private fun swiftRoundTrip(swift: String, code: String, renew: (() -> String)?) {
        val other =
            ProcessBuilder(swift, "--link", folder.newFolder().path)
                .redirectError(ProcessBuilder.Redirect.INHERIT)
                .start()
        try {
            val reader = other.inputStream.bufferedReader()
            val writer = other.outputStream.bufferedWriter()
            fun send(value: String) {
                writer.appendLine(value)
                writer.flush()
            }
            fun receive(): String {
                val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(12)
                while (!reader.ready() && other.isAlive && System.nanoTime() < deadline) Thread
                    .sleep(10)
                check(reader.ready())
                return checkNotNull(reader.readLine())
            }
            send(code)
            Session.openBrowser(folder.newFolder().path, testStore()).use { local ->
                local.changeLink("", LinkCommand.REVIEW, receive())
                assertEquals(LinkStep.REVIEW, local.deviceLink().step)
                val request = local.deviceLink().id
                local.changeLink(request, LinkCommand.NEXT, "")
                send(local.deviceLinkText(request))
                check(receive() == "approved")
                checkNotNull(local.changeLink(request, LinkCommand.NEXT, "")).use { current ->
                    current.openUrl("", "https://android.test/")
                    current.awaitState { side ->
                        side.rows.any { it.url == "https://apple.test/" }
                    }
                    current.changeLink("", LinkCommand.INVITE, "")
                    val offer = current.deviceLink()
                    assertEquals(LinkStep.SHARE, offer.step)
                    send(current.deviceLinkText(offer.id))
                    val digits = receive()
                    current.changeLink(offer.id, LinkCommand.NEXT, "")
                    current.changeLink(offer.id, LinkCommand.APPROVE, digits)
                    send("approved")
                    check(receive() == "complete")
                    current.changeLink(offer.id, LinkCommand.NEXT, "")
                    assertEquals(LinkStep.LINKED, current.deviceLink().step)
                    val state = current.awaitState { it.rows.size == 3 && it.pending == 0uL }
                    assertEquals(
                        setOf(
                            "https://android.test/",
                            "https://apple.test/",
                            "https://another.test/",
                        ),
                        state.rows.map { it.url }.toSet(),
                    )
                    send("list")
                    check(receive() == "ready")
                    val here = current.linkedDevices().single { it.current }
                    send(here.id)
                    check(receive() == "removed")
                    current.awaitState { s -> s.rows.any { it.url == "https://after.test/" } }
                    assertEquals(2, current.linkedDevices().size)
                    current.openUrl("", "https://returned.test/")
                    if (renew != null) {
                        check(receive() == "rotate")
                        val prior = current.deviceLink().endpoint
                        current.setOnline(false)
                        val update = renew()
                        current.openUrl("", "https://pending.test/")
                        send(update)
                        current.changeLink("", LinkCommand.CHANGE_SERVER, "")
                        val enter = current.deviceLink()
                        assertEquals(LinkStep.SERVER_ENTRY, enter.step)
                        current.changeLink(enter.id, LinkCommand.REVIEW, update)
                        val review = current.deviceLink()
                        assertEquals(LinkStep.SERVER_REVIEW, review.step)
                        assertTrue(review.endpoint.contains(prior))
                        current.setOnline(true)
                        current.changeLink(review.id, LinkCommand.CONFIRM_SERVER, "")
                        assertNotEquals(prior, current.deviceLink().endpoint)
                        current.awaitState { s ->
                            s.connected &&
                                s.pending == 0uL &&
                                s.rows.any { it.url == "https://reconnected.test/" }
                        }
                    }
                    check(receive() == "updated")
                }
            }
            check(other.waitFor(4, TimeUnit.SECONDS) && other.exitValue() == 0)
        } finally {
            if (other.isAlive) other.destroyForcibly().waitFor()
        }
    }

    @Test(timeout = 45000)
    fun offlineSplitAndLiveNavigationConverge() {
        val profiles = File(folder.root, "profiles")
        val swift = System.getProperty("mellow.swiftPeer")
        val relay =
            ProcessBuilder(
                    System.getProperty("mellow.lab"),
                    "local",
                    profiles.path,
                    if (swift == null) "2" else "3",
                )
                .redirectError(ProcessBuilder.Redirect.INHERIT)
                .start()
        var observer: Process? = null
        try {
            checkNotNull(relay.inputStream.bufferedReader().readLine())
            val original = File(folder.root, "first")
            val profile = File(profiles, "peer-1.mellow.json").readBytes()
            Session.importProfile(original.path, profile).use { a ->
                Session.open(
                        File(folder.root, "second").path,
                        File(profiles, "peer-2.mellow.json").path,
                    )
                    .use { b ->
                        if (swift != null) {
                            observer =
                                ProcessBuilder(
                                        swift,
                                        File(folder.root, "third").path,
                                        File(profiles, "peer-3.mellow.json").path,
                                    )
                                    .inheritIO()
                                    .start()
                        }
                        a.through(0u)
                        b.through(0u)
                        a.perform(Action.NEW_FOLDER, "", "")
                        val first = a.perform(Action.NEW_TAB, "", "First")
                        val second = a.perform(Action.NEW_TAB, "", "Second")
                        a.perform(Action.NEST, first, "")
                        a.perform(Action.TAB_ENGINE, first, "Gecko")
                        val snapshot = b.through(5u)
                        assertEquals(1u, snapshot.rows[1].depth)
                        val page = b.page(false)
                        b.setOnline(false)
                        b.awaitState { it.status == "Offline" }
                        b.perform(Action.SPLIT, first, "")
                        b.perform(Action.TAB_ENGINE, second, "WebKit")
                        b.perform(Action.GLOBAL_ENGINE, "", "")
                        b.lock()
                        assertTrue(b.sidebar().rows.isEmpty())
                        assertNull(b.evidence(page.id))
                        a.perform(Action.RENAME, first, "Café · Δ")
                        a.perform(Action.NAVIGATE, first, "")
                        a.through(7u)
                        b.unlock()
                        assertEquals(3uL, b.sidebar().pending)
                        assertEquals(5uL, b.sidebar().sequence)
                        b.setOnline(true)

                        val end = if (swift == null) 10uL else 11uL
                        val shared = a.through(end)
                        assertEquals(shared, b.through(end))
                        assertEquals("Café · Δ", shared.rows[1].title)
                        assertNotEquals(snapshot.rows[1].navigationId, shared.rows[1].navigationId)
                        assertEquals("Gecko", shared.rows[1].requested)
                        assertEquals("WebKit", shared.rows[2].requested)
                        assertEquals("Chromium", shared.globalEngine)
                        val order = listOf(first, second)
                        assertEquals(
                            if (swift == null) order else order.reversed(),
                            b.paneIds(first),
                        )
                        a.perform(Action.CLOSE, second, "")
                        assertEquals(a.through(end + 1u), b.through(end + 1u))
                        assertFalse(b.sidebar().rows[1].split)
                    }
            }
            Session.open(original.path, File(original, "paired.mellow.json").path).use { restarted
                ->
                assertEquals(
                    "Café · Δ",
                    restarted.through(if (swift == null) 11u else 12u).rows.last().title,
                )
            }
            observer?.let {
                assertTrue(it.waitFor(12, TimeUnit.SECONDS))
                assertEquals(0, it.exitValue())
            }
        } finally {
            listOfNotNull(observer, relay).forEach {
                it.destroy()
                if (!it.waitFor(2, TimeUnit.SECONDS)) it.destroyForcibly().waitFor()
            }
        }
    }
}
