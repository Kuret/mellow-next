package app.mellownext.lab

import app.mellownext.core.Action
import app.mellownext.core.Session
import app.mellownext.core.Sidebar
import java.io.File
import java.util.concurrent.TimeUnit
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
        error("Timed out during the Space sync test ($step).")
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

    @Test(timeout = 120000)
    fun offlineRenameSurvivesLockDuringRemoteNavigation() {
        val swift = System.getProperty("mellow.swiftPeer")
        assumeNotNull(swift)
        val profiles = File(folder.root, "profiles")
        val relay =
            start(
                System.getProperty("mellow.lab"),
                "local",
                profiles.path,
                "5",
                "150",
                "--direct-tls",
            )
        val output = relay.inputStream.bufferedReader()
        waitFor("relay") { output.ready() || !relay.isAlive }
        checkNotNull(output.readLine())
        fun profile(n: Int) = File(profiles, "peer-$n.mellow.json").path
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
        owner.openUrl("", "https://shared.test/one")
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
        protected.navigate(ferry.id, ferry.navigationId, "https://ferry.test/two")
        isolated.navigate(cabin.id, cabin.navigationId, "https://cabin.test/two")
        owner.openUrl("", "https://shared.test/two")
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
