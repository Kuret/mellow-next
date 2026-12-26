package app.mellownext.lab

import app.mellownext.core.Action
import app.mellownext.core.Session
import app.mellownext.core.Sidebar
import java.io.File
import java.util.concurrent.TimeUnit
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class SessionTest {
    @get:Rule val folder = TemporaryFolder()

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
    }.also { assertEquals(0uL, it.conflicts) }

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
