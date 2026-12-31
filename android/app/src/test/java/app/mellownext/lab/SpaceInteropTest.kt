package app.mellownext.lab

import app.mellownext.core.Action
import app.mellownext.core.Change
import app.mellownext.core.Layout
import app.mellownext.core.LiveDocument
import app.mellownext.core.Session
import app.mellownext.core.Sidebar
import app.mellownext.core.Visit
import java.io.File
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.*
import org.junit.Assume.assumeNotNull
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** All five peers have separate stores and identities. Two run the actual Swift bindings. */
class SpaceInteropTest {
    @get:Rule val folder = TemporaryFolder()
    private val processes = mutableListOf<Process>()
    private val sessions = mutableListOf<Session>()

    @After
    fun finish() {
        sessions.asReversed().forEach { it.close() }
        processes.asReversed().forEach {
            it.destroy()
            if (!it.waitFor(2, TimeUnit.SECONDS)) it.destroyForcibly().waitFor()
        }
    }

    private fun start(vararg args: String) =
        ProcessBuilder(*args).redirectError(ProcessBuilder.Redirect.INHERIT).start().also {
            processes.add(it)
        }

    private fun Session.retain() = also { sessions.add(it) }

    private fun waitFor(step: String, check: () -> Boolean) {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(25)
        do {
            if (check()) return
            Thread.sleep(10)
        } while (System.nanoTime() < deadline)
        error("Timed out during the interop test ($step).")
    }

    private fun synced(peer: Session, check: (Sidebar) -> Boolean): Boolean {
        val view = peer.sidebar()
        return view.connected && view.pending == 0uL && view.conflicts == 0uL && check(view)
    }

    private inner class SwiftPeer(val process: Process) {
        private val input = process.inputStream.bufferedReader()

        fun expect(event: String) {
            waitFor(event) { input.ready() || !process.isAlive }
            assertEquals(event, input.readLine())
        }

        fun proceed() {
            process.outputStream.write("continue\n".toByteArray())
            process.outputStream.flush()
        }

        fun complete() {
            assertTrue(process.waitFor(25, TimeUnit.SECONDS))
            assertEquals(0, process.exitValue())
        }
    }

    private fun startRelay(peers: Int, rtt: Int): (Int) -> String {
        val profiles = File(folder.root, "profiles")
        val relay =
            start(
                System.getProperty("mellow.lab"),
                "local",
                profiles.path,
                "$peers",
                "$rtt",
                "--direct-tls",
            )
        val output = relay.inputStream.bufferedReader()
        waitFor("relay") { output.ready() || !relay.isAlive }
        checkNotNull(output.readLine())
        return { File(profiles, "peer-$it.mellow.json").path }
    }

    private fun peers(mode: String): Triple<Session, Session, SwiftPeer> {
        val swift = System.getProperty("mellow.swiftPeer")
        assumeNotNull(swift)
        val profile = startRelay(3, 80)
        fun client(n: Int) = Session.open(folder.newFolder().path, profile(n)).retain()
        val writer = client(1)
        val viewer = client(2)
        val apple = SwiftPeer(start(checkNotNull(swift), mode, folder.newFolder().path, profile(3)))
        return Triple(writer, viewer, apple)
    }

    @Test(timeout = 90000)
    fun reconnectKeepsTheLoadedPaneFocusedUntilTheNewPaneIsSelected() {
        val swift = System.getProperty("mellow.swiftPeer")
        assumeNotNull(swift)
        val profile = startRelay(2, 80)
        val writer = Session.open(folder.newFolder().path, profile(1)).retain()
        val apple =
            SwiftPeer(
                start(checkNotNull(swift), "--reconnect-split", folder.newFolder().path, profile(2))
            )

        val a = writer.openUrl("", "https://ferry.test/pier").id
        waitFor("first tab confirmed") { synced(writer) { it.rows.singleOrNull()?.id == a } }
        apple.expect("offline $a")

        val b = writer.openUrl("", "https://ferry.test/cove").id
        writer.splitTabs(a, b, false)
        val tabs = listOf(a, b)
        waitFor("split confirmed") {
            synced(writer) { view -> view.rows.size == tabs.size && view.rows.all { it.split } } &&
                writer.layout(a)?.panes?.map { it.tab } == tabs
        }
        val sequence = writer.sidebar().sequence
        val split = checkNotNull(writer.layout(a))
        apple.proceed()
        apple.expect("reconnected $sequence ${split.revision}")
        apple.proceed()
        apple.complete()
    }

    @Test(timeout = 90000)
    fun nestedSplitsReopenOnTheOtherPlatformAfterAGroupClose() {
        val (writer, viewer, apple) = peers("--undo")
        val urls = listOf("pier", "cove", "jetty").map { "https://ferry.test/$it" }
        val ids = urls.map { writer.openUrl("", it).id }
        writer.splitTabs(ids[0], ids[1], false)
        writer.splitTabs(ids[0], ids[2], true)
        val split = checkNotNull(writer.layout(ids[0]))
        writer.setDivider(split.gridId, split.revision, split.dividers.first().id, 63u, true)
        fun checkSplit(previous: List<String>): List<String> {
            waitFor("nested split") {
                listOf(writer, viewer).all { session ->
                    synced(session) { view ->
                        view.rows.map { it.url } == urls &&
                            view.rows.none { it.id in previous } &&
                            session
                                .layout(view.rows[0].id)
                                ?.dividers
                                ?.firstOrNull()
                                ?.firstPercent == 63.toUByte()
                    }
                }
            }
            val rows = viewer.sidebar().rows
            assertEquals(rows, writer.sidebar().rows)
            assertEquals(2, checkNotNull(viewer.layout(rows[0].id)).dividers.size)
            return rows.map { it.id }
        }
        checkSplit(emptyList())
        apple.expect("offline")
        val picks = writer.sidebar().rows.reversed().map { it.pick() }
        writer.closeSelected(writer.reviewClose("", picks))
        waitFor("close from Kotlin") {
            listOf(writer, viewer).all { session -> synced(session) { it.rows.isEmpty() } }
        }
        apple.proceed()
        apple.expect("reopened")
        val reopened = checkSplit(ids)
        assertTrue(writer.savedTabs("").isEmpty())
        assertTrue(viewer.savedTabs("").isEmpty())
        apple.proceed()
        apple.expect("closed")
        waitFor("close from Swift") {
            listOf(writer, viewer).all { session -> synced(session) { it.rows.isEmpty() } }
        }
        viewer.reopen("")
        val latest = checkSplit(reopened)
        assertTrue(latest.none { it in ids })
        assertTrue(writer.savedTabs("").isEmpty())
        apple.proceed()
        apple.expect("restored-again")

        val again = writer.sidebar().rows.map { it.pick() }
        writer.closeSelected(writer.reviewClose("", again))
        waitFor("third close") {
            listOf(writer, viewer).all { session -> synced(session) { it.rows.isEmpty() } }
        }
        apple.proceed()
        apple.expect("offline-undo")
        viewer.setOnline(false)
        waitFor("second offline peer") { !viewer.sidebar().connected }
        val offline = viewer.reopen("")
        val live = LiveDocument(offline, "Jetty")
        live.commit(viewer, offline.url, true)
        live.userInput()
        val winning = writer.reopen("")
        assertEquals(winning.id, offline.id)
        assertTrue(offline.navigationId != winning.navigationId)
        waitFor("first undo confirmed") { synced(writer) { it.rows.size == urls.size } }
        viewer.setOnline(true)
        val once = checkSplit(latest)
        assertEquals(Change.UNCHANGED, live.change(viewer))
        assertFalse(live.shouldFollow())
        live.close()
        val grid = checkNotNull(writer.layout(once[0]))
        apple.proceed()
        apple.expect("agreed ${grid.revision}")
        assertEquals(once, checkSplit(latest))
        assertTrue(viewer.savedTabs("").isEmpty())
        assertTrue(writer.savedTabs("").isEmpty())
        apple.proceed()
        apple.complete()
    }

    @Test(timeout = 90000)
    fun stalePhoneSwapsRetryAfterOtherDevicesChangeTheSplit() {
        val swift = System.getProperty("mellow.swiftPeer")
        assumeNotNull(swift)
        val profile = startRelay(5, 80)
        val clients = (1..3).map { Session.open(folder.newFolder().path, profile(it)).retain() }
        val (writer, viewer, resizer) = clients
        val phones =
            (1..2).map { turn ->
                SwiftPeer(
                    start(
                        checkNotNull(swift),
                        "--handoff",
                        folder.newFolder().path,
                        profile(3 + turn),
                        "$turn",
                    )
                )
            }

        val urls = listOf("pier", "cove", "jetty").map { "https://ferry.test/$it" }
        val (pier, cove, jetty) = urls.map { writer.openUrl("", it).id }
        val ids = listOf(pier, cove, jetty)
        writer.splitTabs(pier, cove, false)
        writer.splitTabs(pier, jetty, true)
        fun agreed(step: String, order: List<String>, percent: Int): Layout {
            waitFor(step) {
                clients.all { session ->
                    synced(session) { it.rows.size == ids.size } &&
                        session.layout(pier)?.let { grid ->
                            grid.panes.map { it.tab } == order &&
                                grid.dividers.first().firstPercent == percent.toUByte()
                        } == true
                }
            }
            for (session in clients) {
                val rows = session.sidebar().rows
                assertEquals(ids, rows.map { it.id })
                assertEquals(urls, rows.map { it.url })
            }
            val grids = clients.map { checkNotNull(it.layout(pier)) }
            assertEquals(1, grids.map { it.gridId to it.revision }.toSet().size)
            assertEquals(1, grids.map { grid -> grid.panes to grid.dividers }.toSet().size)
            return grids.first()
        }

        val shown = agreed("initial split", listOf(pier, jetty, cove), 50)
        phones.forEach { it.expect("captured ${shown.revision}") }
        val sequence = writer.sidebar().sequence
        viewer.swapPane(shown.gridId, shown.revision, pier)
        val moved = agreed("swap from Kotlin", listOf(jetty, pier, cove), 50)
        val divider = moved.dividers.first()
        resizer.setDivider(moved.gridId, moved.revision, divider.id, 63u, divider.vertical)
        agreed("resize from Kotlin", listOf(jetty, pier, cove), 63)

        val orders = listOf(listOf(jetty, cove, pier), listOf(pier, cove, jetty))
        for ((phone, order) in phones.zip(orders)) {
            phone.proceed()
            val grid = agreed("retry from Swift", order, 63)
            phone.expect("swapped ${grid.revision}")
        }
        phones.forEach { it.proceed() }
        val latest = agreed("final split", orders.last(), 63)
        phones.forEach { it.expect("agreed ${latest.revision}") }
        assertEquals(shown.gridId, latest.gridId)
        assertEquals(shown.panes.map { it.id }, latest.panes.map { it.id })
        // Two Kotlin edits and one retry from each phone. No stale swap was sent.
        clients.forEach { assertEquals(sequence + 4uL, it.sidebar().sequence) }
        phones.forEach { it.proceed() }
        phones.forEach { it.complete() }
    }

    @Test(timeout = 90000)
    fun eachVisibleSidebarHasOneVoteInTheTimingCheck() {
        val (writer, viewer, apple) = peers("--timing")
        val id = writer.perform(Action.NEW_FOLDER, "", "Harbour")
        val peers = listOf(writer, viewer)
        for (peer in peers) {
            waitFor("initial folder") { synced(peer) { it.rows.singleOrNull()?.id == id } }
            peer.setSidebarCheck(true)
            waitFor("start") { peer.sidebarMark(peer.sidebar().sequence) != null }
        }
        fun report(peer: Session, expected: String) {
            waitFor("visible name") {
                synced(peer) { it.rows.singleOrNull()?.title == expected }
            }
            val revision = peer.sidebar().sequence
            val ticket = checkNotNull(peer.sidebarMark(revision)?.ticket)
            repeat(2) { peer.sidebarDrawn(revision, ticket) }
            assertNull(peer.sidebarMark(revision)?.ticket)
        }
        apple.expect("ready")
        writer.perform(Action.RENAME, id, "East quay")
        apple.proceed()
        report(viewer, "East quay")
        apple.expect("covered")
        waitFor("first reply") { writer.sidebarCheck()?.result?.contains("1 of 2 replied") == true }
        apple.proceed()
        apple.expect("drawn")
        waitFor("later reply") { writer.sidebarCheck()?.result?.contains("2 of 2 replied") == true }
        val text = checkNotNull(writer.sidebarReport())
        assertTrue(text.contains("\n2\t2\t") && text.contains("V1 ") && text.contains("V2 "))
        assertTrue(!text.contains("East quay") && !text.contains("Ferry"))
        apple.proceed()
        for (peer in peers) report(peer, "Ferry")
        apple.complete()
        for (peer in peers) {
            assertEquals(3uL, peer.sidebar().sequence)
            peer.setSidebarCheck(false)
        }
    }

    @Test(timeout = 120000)
    fun fivePeersHandOffTabsWhileTheLatePeerKeepsItsProtectedSpaceLocked() {
        val swift = System.getProperty("mellow.swiftPeer")
        assumeNotNull(swift)
        val profile = startRelay(5, 150)
        val roots = (1..3).map { Session.open(folder.newFolder().path, profile(it)).retain() }
        val (opener, mover, closer) = roots
        val password = "the morning ferry goes east"
        val spaceName = "Ferry ledger"
        val protected =
            opener.createNamedProtected(opener.beginProtected(), spaceName, password).retain()
        val publicAnchor = opener.openUrl("", "https://quay.test/anchor")
        val protectedAnchor = protected.openUrl("", "https://ferry-ledger.test/anchor")
        opener.rememberVisit(publicAnchor.id, publicAnchor.navigationId)
        protected.rememberVisit(protectedAnchor.id, protectedAnchor.navigationId)
        assertEquals(publicAnchor.url, opener.recent().single().url)
        assertEquals(protectedAnchor.url, protected.recent().single().url)
        val entry = opener.protectedSpaces().single()
        waitFor("protected directory on Kotlin") {
            roots.all { it.protectedSpaces().singleOrNull() == entry }
        }
        val children =
            listOf(protected) +
                roots.drop(1).map { root ->
                    root.openProtected(root.beginProtected(), entry.id, password).retain()
                }
        fun apple(n: Int, role: String) =
            SwiftPeer(
                start(checkNotNull(swift), "--spaces", folder.newFolder().path, profile(n), role)
            )

        val editor = apple(4, "handoff-editor")
        val late = apple(5, "handoff-late")
        fun settled(
            step: String,
            sessions: List<Session>,
            visits: List<Visit>,
            names: Map<String, String>,
        ): List<Sidebar> {
            val ids = visits.map { it.id }
            waitFor(step) {
                val sequence = sessions.first().sidebar().sequence
                sessions.all { session ->
                    synced(session) { side ->
                        !side.locked &&
                            side.sequence == sequence &&
                            side.rows.map { it.id } == ids &&
                            side.rows.all { it.title == (names[it.id] ?: it.host) }
                    }
                }
            }
            val states = sessions.map { it.sidebar() }
            assertTrue(states.all { it.rows == states.first().rows && it.essentials.isEmpty() })
            sessions.forEach { session ->
                visits.forEach { assertEquals(it, session.currentVisit(it.id)) }
            }
            return states
        }

        fun stage(
            step: String,
            publicVisits: List<Visit>,
            protectedVisits: List<Visit>,
            names: Map<String, String> = emptyMap(),
        ): ULong {
            val home = settled(step, roots, publicVisits, names)
            val secret = settled("$step in the protected Space", children, protectedVisits, names)
            assertTrue(secret.all { it.spaceName == spaceName })
            assertEquals("Protected Space 1", entry.label)
            for ((root, state) in roots.zip(home)) {
                assertEquals(entry, root.protectedSpaces().single())
                assertNotEquals(spaceName, state.spaceName)
                assertTrue(state.spaces.none { it.name == spaceName || it.id == entry.id })
                assertTrue(root.findTabs("", "ferry-ledger.test", 10u).isEmpty())
                assertTrue(root.findTabs("", spaceName, 10u).isEmpty())
                protectedVisits.forEach { assertNull(root.currentVisit(it.id)) }
            }
            editor.expect("$step ${home.first().sequence} ${secret.first().sequence}")
            late.expect("$step ${home.first().sequence}")
            return secret.first().sequence
        }

        stage("ready", listOf(publicAnchor), listOf(protectedAnchor))
        val publicTab = opener.openUrl("", "https://quay.test/handoff")
        val protectedTab = protected.openUrl("", "https://ferry-ledger.test/handoff")
        fun proceed() = listOf(editor, late).forEach { it.proceed() }
        proceed()
        stage("opened", listOf(publicAnchor, publicTab), listOf(protectedAnchor, protectedTab))

        mover.perform(Action.MOVE_UP, publicTab.id, "")
        children[1].perform(Action.MOVE_UP, protectedTab.id, "")
        proceed()
        stage("moved", listOf(publicTab, publicAnchor), listOf(protectedTab, protectedAnchor))

        proceed()
        val names =
            mapOf(
                publicTab.id to "Quay map",
                protectedTab.id to "Ferry manifest",
                protectedAnchor.id to "Night crossing",
            )
        stage(
            "renamed",
            listOf(publicTab, publicAnchor),
            listOf(protectedTab, protectedAnchor),
            names,
        )

        waitFor("repeat visits written from Swift") {
            roots.all { root ->
                val visits = root.historyPage("MAP handoff", "", 4u).entries
                visits.map { it.url } == listOf(publicTab.url, publicTab.url) &&
                    visits.all { it.visitedMs > 0L } &&
                    visits[0].id != visits[1].id
            }
        }
        closer.closeTab(publicTab.id)
        children[2].closeTab(protectedTab.id)
        proceed()
        val head = stage("closed", listOf(publicAnchor), listOf(protectedAnchor), names)
        roots.forEach { assertNull(it.currentVisit(publicTab.id)) }
        children.forEach { assertNull(it.currentVisit(protectedTab.id)) }

        val timeline = opener.historyPage("", "", 10u)
        assertEquals(3, timeline.entries.size)
        roots.forEach { root ->
            assertEquals(timeline, root.historyPage("", "", 10u))
            assertEquals(publicTab.url, root.historySuggestions("map", 5u).single().url)
            assertTrue(root.historySuggestions("ferry-ledger", 5u).isEmpty())
        }
        closer.clearHistory()
        proceed()
        late.expect("reopened $head")
        waitFor("the linked history clear") { roots.all { it.recent().isEmpty() } }
        assertEquals(protectedAnchor.url, protected.recent().single().url)
        children.drop(1).forEach { assertTrue(it.recent().isEmpty()) }
        late.proceed()
        listOf(editor, late).forEach { it.complete() }
    }

    @Test(timeout = 120000)
    fun offlineRenameSurvivesLockDuringRemoteNavigation() {
        val swift = System.getProperty("mellow.swiftPeer")
        assumeNotNull(swift)
        val profile = startRelay(5, 150)
        fun client(n: Int) = Session.open(folder.newFolder().path, profile(n)).retain()
        fun apple(n: Int, mode: String) =
            SwiftPeer(
                start(checkNotNull(swift), "--spaces", folder.newFolder().path, profile(n), mode)
            )

        val owner = client(1)
        val reader = client(2)
        val locked = client(3)
        val password = "the morning ferry goes east"
        val protected =
            owner.createNamedProtected(owner.beginProtected(), "Ferries", password).retain()
        val isolated = owner.createIsolated("Cabins").retain()
        val shared = owner.openUrl("", "https://shared.test/one")
        val cabin = isolated.openUrl("", "https://cabin.test/one")
        val ferry = protected.openUrl("", "https://ferry.test/one")
        protected.rememberVisit(ferry.id, ferry.navigationId)
        val swiftPeers = listOf(apple(4, "offline"), apple(5, "online"))

        waitFor("initial tabs") {
            listOf(reader, locked).all {
                synced(it) { state -> state.rows.size == 1 } &&
                    it.protectedSpaces().size == 1 &&
                    it.isolatedSpaces().size == 1
            }
        }
        fun unlock(root: Session) =
            root.openProtected(root.beginProtected(), root.protectedSpaces().single().id, password)
        val witness = unlock(reader).retain()
        val open = locked.openIsolated(locked.isolatedSpaces().single().id).retain()
        unlock(locked).use { first ->
            waitFor("before locking") {
                listOf(first, witness).all {
                    synced(it) { state -> state.rows.singleOrNull()?.id == ferry.id }
                }
            }
            first.lock()
            assertTrue(first.sidebar().locked)
        }
        swiftPeers.forEach { it.expect("locked") }
        reader.setOnline(false)
        waitFor("Kotlin offline") { !reader.sidebar().connected && !witness.sidebar().connected }
        reader.perform(Action.RENAME, shared.id, "Passenger guide")
        assertEquals(1uL, reader.sidebar().pending)
        owner.perform(Action.RENAME, shared.id, "Route map")
        isolated.perform(Action.RENAME, cabin.id, "Cliff cabin")
        protected.navigate(ferry.id, ferry.navigationId, "https://ferry.test/two")
        isolated.navigate(cabin.id, cabin.navigationId, "https://cabin.test/two")
        owner.openUrl("", "https://shared.test/two")
        waitFor("online names") {
            synced(locked) { view -> view.rows.any { it.title == "Route map" } } &&
                synced(open) { it.rows.singleOrNull()?.title == "Cliff cabin" }
        }
        reader.setOnline(true)
        waitFor("conflict on the phone") {
            val state = reader.sidebar()
            state.connected &&
                state.pending == 0uL &&
                state.conflicts == 1uL &&
                reader.editReviews("").size == 1
        }
        assertTrue(witness.editReviews("").isEmpty())
        assertTrue(owner.editReviews("").isEmpty())
        val phone = BrowserState(reader)
        try {
            val review = reader.editReviews(phone.side.spaceId).single()
            assertEquals("Passenger guide", review.mine)
            assertEquals("Route map", review.current)
            phone.show(Card.EditReviews)
            phone.reviewEdit(review)
            phone.dismiss()
            phone.resolveEdit(review, true)
            runBlocking { phone.drain() }
            assertEquals(review, reader.editReviews("").single())
            phone.show(Card.EditReviews)
            phone.reviewEdit(review)
            assertEquals(Card.ResolveEdit, phone.sheet?.card)
            phone.resolveEdit(review, false)
            runBlocking { phone.drain() }
            assertNull(phone.sheet)
            assertTrue(reader.editReviews("").isEmpty())
            assertEquals("Route map", phone.side.item(shared.id)?.title)
            assertEquals(0uL, phone.side.pending)
        } finally {
            phone.close()
        }
        waitFor("navigation while locked") {
            synced(witness) { it.rows.singleOrNull()?.url == "https://ferry.test/two" } &&
                synced(open) { it.rows.singleOrNull()?.url == "https://cabin.test/two" } &&
                synced(locked) { it.rows.size == 2 }
        }
        assertTrue(locked.findTabs("", "ferry", 10u).isEmpty())
        assertTrue(locked.recent().isEmpty())
        val reopened = unlock(locked).retain()
        swiftPeers.forEach { it.proceed() }
        swiftPeers.forEach { it.expect("open") }
        val privateTabs = listOf(protected, witness, reopened)
        waitFor("Swift edits") {
            privateTabs.all { session ->
                synced(session) {
                    it.rows.size == 2 &&
                        it.rows.any { row ->
                            row.id == ferry.id &&
                                row.url == "https://ferry.test/two" &&
                                row.title == "Ferry at dawn"
                        }
                }
            }
        }
        waitFor("Swift resolution") {
            listOf(isolated, open).all { session ->
                synced(session) { it.rows.singleOrNull()?.title == "Forest lodge" } &&
                    session.editReviews("").isEmpty()
            }
        }
        val returning = witness.sidebar().rows.single { it.url == "https://ferry.test/return" }
        witness.perform(Action.CLOSE, returning.id, "")
        swiftPeers.forEach { it.proceed() }
        waitFor("Kotlin close") {
            privateTabs.all { synced(it) { state -> state.rows.singleOrNull()?.id == ferry.id } }
        }
        swiftPeers.forEach { it.complete() }
        assertEquals(1, protected.recent().size)
        assertTrue(witness.recent().isEmpty())
        assertTrue(reopened.recent().isEmpty())
        listOf(owner, reader, locked).forEach {
            assertTrue(it.findTabs("", "ferry", 10u).isEmpty())
            assertEquals(2, it.sidebar().rows.size)
        }
    }
}
