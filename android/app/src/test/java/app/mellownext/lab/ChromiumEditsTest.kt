package app.mellownext.lab

import app.mellownext.core.Session
import java.util.UUID
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ChromiumEditsTest {
    @get:Rule val folder = TemporaryFolder()

    private class FakeBridge(private val available: Boolean = true) : ChromiumEdits.Bridge {
        var installs = 0
        var closes = 0
        var world: String? = null
        var listener: String? = null
        var script: String? = null
        var dispatch: ((Any, String?, String?) -> Unit)? = null

        override fun supported() = available

        override fun install(
            target: Any,
            world: String,
            listener: String,
            script: String,
            onMessage: (Any, String?, String?) -> Unit,
        ): ChromiumEdits.Registration {
            installs++
            this.world = world
            this.listener = listener
            this.script = script
            dispatch = onMessage
            return object : ChromiumEdits.Registration {
                override fun close() {
                    closes++
                }
            }
        }
    }

    private fun ordinaryTab(core: Session): MobileTab {
        val row = core.sidebar().rows.single()
        return MobileTab(
            row,
            Engine.Chromium,
            { _, _ -> },
            { _, _ -> fail() },
            MobileSites(core.mobileSiteId()),
        )
    }

    @Test
    fun ordinaryTabsInstallOnceAndRejectInvalidOrLateMessages() {
        Session.open(folder.newFolder().path, null).use { core ->
            core.openUrl("", "https://example.test/form")
            val page = ordinaryTab(core)
            page.started()
            page.committed("https://example.test/form", true)
            page.finished(true)

            val bridge = FakeBridge()
            val target = Any()
            var alive = true
            val edits = ChromiumEdits(page, { alive && it === target }, bridge)

            assertTrue(edits.installTarget(target))
            // Second call must be a no-op so BFCache is never purged by reconfiguration.
            assertFalse(edits.installTarget(target))
            assertEquals(1, bridge.installs)
            assertEquals(ChromiumEdits.WORLD, bridge.world)
            assertEquals(ChromiumEdits.LISTENER, bridge.listener)
            assertEquals(ChromiumEdits.SCRIPT, bridge.script)

            // Reject non-web schemes, non-constant payloads, wrong source, and inactive view.
            assertFalse(edits.receive(target, "file", ChromiumEdits.SIGNAL))
            assertFalse(edits.receive(target, "data", ChromiumEdits.SIGNAL))
            assertFalse(edits.receive(target, "chrome-error", ChromiumEdits.SIGNAL))
            assertFalse(edits.receive(target, null, ChromiumEdits.SIGNAL))
            assertFalse(edits.receive(target, "https", null))
            assertFalse(edits.receive(target, "https", "secret field text"))
            assertFalse(edits.receive(Any(), "https", ChromiumEdits.SIGNAL))
            alive = false
            assertFalse(edits.receive(target, "https", ChromiumEdits.SIGNAL))
            assertFalse(page.edited)

            // Valid edit signal marks edited without altering URL or GET/localResult status.
            alive = true
            bridge.dispatch!!.invoke(target, "https", ChromiumEdits.SIGNAL)
            assertTrue(page.edited)
            assertEquals("https://example.test/form", page.url)
            assertFalse(page.localResult)

            // New cross-document commit clears edited, then destroy blocks late delivery.
            page.started()
            page.committed("https://example.test/next", true)
            assertFalse(page.edited)
            edits.close()
            assertEquals(1, bridge.closes)
            assertFalse(edits.receive(target, "https", ChromiumEdits.SIGNAL))
            assertFalse(page.edited)
            assertFalse(edits.installTarget(target))
            page.destroy()
        }
    }

    @Test
    fun unsupportedProviderAndNonOrdinaryContextsSkipInstallation() {
        Session.open(folder.newFolder().path, null).use { core ->
            core.openUrl("", "https://example.test/")
            val row = core.sidebar().rows.single()

            val ordinary = ordinaryTab(core)
            val unsupported = FakeBridge(available = false)
            assertFalse(ChromiumEdits(ordinary, { true }, unsupported).installTarget(Any()))
            assertEquals(0, unsupported.installs)

            val isolated =
                MobileTab(
                    row,
                    Engine.Chromium,
                    { _, _ -> },
                    { _, _ -> fail() },
                    MobileSites(core.mobileSiteId()),
                    partition = MobilePartition("space", "space-profile", protectedSpace = false),
                )
            val protectedTab =
                MobileTab(
                    row,
                    Engine.Chromium,
                    { _, _ -> },
                    { _, _ -> fail() },
                    sites = null,
                    partition = MobilePartition("secret", "secret-profile", protectedSpace = true),
                )
            val privateTab =
                MobileTab(
                    row,
                    Engine.Gecko,
                    { _, _ -> },
                    { _, _ -> fail() },
                    MobileSites(core.mobileSiteId()),
                    privateContext = "preview",
                )
            val comparisonTab =
                MobileTab(
                    row,
                    Engine.Chromium,
                    { _, _ -> },
                    { _, _ -> fail() },
                    MobileSites(UUID.randomUUID().toString(), testing = true),
                    comparison = ComparisonChannel({}, {}),
                )

            for (tab in listOf(isolated, protectedTab, privateTab, comparisonTab)) {
                assertFalse(ChromiumEdits.eligible(tab))
                val bridge = FakeBridge()
                val edits = ChromiumEdits(tab, { true }, bridge)
                assertFalse(edits.installTarget(Any()))
                assertEquals(0, bridge.installs)
                assertFalse(edits.receive(Any(), "https", ChromiumEdits.SIGNAL))
                assertFalse(tab.edited)
                tab.destroy()
            }
            ordinary.destroy()
        }
    }
}
