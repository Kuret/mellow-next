package app.mellownext.lab

import android.graphics.Color
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.webkit.WebViewFeature
import app.mellownext.core.Evidence
import app.mellownext.core.Session
import java.io.File
import java.util.UUID
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith

/** Real renderers with an in-app, loopback-only origin. No profile import or sync. */
@RunWith(AndroidJUnit4::class)
class SiteDataInstrumentedTest {
    @Test fun geckoSessions() = exercise(Engine.Gecko)

    @Test fun webViewProfiles() = exercise(Engine.Chromium)

    private fun exercise(engine: Engine) {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        check(context.packageName == "app.mellownext.checks")
        val dir = File(context.cacheDir, "device-check-" + UUID.randomUUID())
        check(dir.mkdir())
        try {
            ActivityScenario.launch(ComponentActivity::class.java).use { scenario ->
                lateinit var activity: ComponentActivity
                scenario.onActivity { activity = it }
                val app = activity.application as LabApplication
                Session.open(dir.absolutePath, null).use { origin ->
                    runBlocking {
                        withContext(Dispatchers.Main) {
                            if (engine == Engine.Chromium) {
                                assumeTrue(
                                    WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)
                                )
                            }
                            val actions = MobileActions(extension = { app.blocker })
                            var wrongIcons = 0
                            StorageTrial(origin, engine, app::eraseSites) { tab, probe, restored ->
                                    val driver = actions.factory(tab)
                                    tab.driver = driver
                                    val view = driver.attach(activity)
                                    activity.setContentView(view)
                                    tab.lifecycle(true, true)
                                    try {
                                        val fresh = if (restored) 0u else 1u
                                        verify(origin, probe.id, tab, 1u, fresh)
                                        tab.refresh()
                                        verify(origin, probe.id, tab, 2u, fresh)
                                        if (engine == Engine.Gecko && !expectedIcon(tab))
                                            wrongIcons++
                                    } finally {
                                        (view.parent as? ViewGroup)?.removeView(view)
                                        driver.release(view)
                                    }
                                }
                                .run()
                            assertEquals("Unexpected GeckoView site icons", 0, wrongIcons)
                        }
                    }
                }
            }
        } finally {
            dir.deleteRecursively()
        }
    }

    // The local page links one black pixel. Only regular Gecko tabs run
    // the navigation extension, which renders a 24x24 copy in the page.
    private suspend fun expectedIcon(tab: MobileTab): Boolean {
        if (tab.privateContext != null) return tab.icon == null
        withTimeoutOrNull(4000) {
            while (tab.icon == null) delay(35)
        }
        val icon = tab.icon ?: return false
        return icon.width == 24 &&
            icon.height == 24 &&
            (0..23).all { y -> (0..23).all { x -> icon.getPixel(x, y) == Color.BLACK } }
    }

    private suspend fun verify(
        origin: Session,
        id: String,
        tab: MobileTab,
        requests: UInt,
        fresh: UInt,
    ) {
        fun evidence(): Evidence = checkNotNull(origin.evidence(id))
        val found =
            withTimeoutOrNull(45_000) {
                var current = evidence()
                while (current.ready < requests || tab.loading) {
                    check(tab.alive && tab.failure == null) { tab.failure ?: "The tab closed." }
                    delay(35)
                    current = evidence()
                }
                current
            }
        checkNotNull(found) { "Timed out waiting for ${tab.engine}. ${evidence()}" }
        val report = "${tab.engine} on request $requests. $found"
        assertNull(report, tab.failure)
        assertEquals(report, requests, found.ready)
        assertEquals(report, requests, found.stored)
        assertEquals(report, 0u, found.leaks)
        assertEquals(report, fresh, found.fresh)
        assertEquals(report, requests - fresh, found.restored)
        assertEquals(report, requests - 1u, found.reusedTab)
    }
}
