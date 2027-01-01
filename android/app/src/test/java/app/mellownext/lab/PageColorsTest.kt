package app.mellownext.lab

import android.content.Intent
import android.content.res.Configuration
import android.net.Uri
import android.view.View
import android.webkit.ServiceWorkerController
import android.webkit.WebView
import androidx.activity.ComponentActivity
import app.mellownext.core.Session
import kotlinx.coroutines.Dispatchers
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.mozilla.geckoview.GeckoRuntimeSettings
import org.robolectric.Robolectric
import org.robolectric.RuntimeEnvironment
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config

@RunWith(BrowserTestRunner::class)
@Config(
    sdk = [35],
    shadows =
        [
            ShadowWorkers::class,
            ShadowWebViewFeature::class,
            ShadowWebViewCompat::class,
            ShadowWebSettingsCompat::class,
            ShadowBackForwardCacheSettings::class,
            ShadowComparisonChannel::class,
        ],
)
class PageColorsTest {
    @get:Rule val folder = TemporaryFolder()

    private fun Configuration.withNight(on: Boolean) =
        Configuration(this).apply {
            uiMode =
                (uiMode and Configuration.UI_MODE_NIGHT_MASK.inv()) or
                    if (on) Configuration.UI_MODE_NIGHT_YES else Configuration.UI_MODE_NIGHT_NO
        }

    /** The one attribute that WebView reads to answer prefers-color-scheme. */
    private fun dark(view: View): Boolean {
        val values = view.context.theme.obtainStyledAttributes(intArrayOf(android.R.attr.isLightTheme))
        try {
            assertTrue(values.hasValue(0))
            return !values.getBoolean(0, true)
        } finally {
            values.recycle()
        }
    }

    // WebView is a ViewGroup, so a child sees the notice that WebView gets.
    private class Notices(view: WebView) : View(view.context) {
        var count = 0

        override fun onConfigurationChanged(newConfig: Configuration) {
            count++
        }
    }

    private fun withPage(
        night: String,
        block: (ActivityController<ComponentActivity>, ChromiumPage, WebView) -> Unit,
    ) {
        RuntimeEnvironment.setQualifiers("+$night")
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            core.openUrl("", "https://lake.test/")
            val tab =
                MobileTab(
                    core.sidebar().rows.single(),
                    Engine.Chromium,
                    { page, action -> page.document.action(core) },
                    { _, _ -> fail() },
                    sites = MobileSites(core.mobileSiteId()),
                    filter = openFilter(),
                )
            val adapter = ChromiumPage(tab, Dispatchers.Unconfined) { _, _ -> ServiceWorkerController.getInstance() }
            tab.driver = adapter
            try {
                block(screen, adapter, adapter.attach(screen.get()) as WebView)
            } finally {
                tab.destroy()
            }
        }
        screen.pause().stop().destroy()
    }

    @Test
    fun aNewPageStartsWithTheSystemSetting() {
        withPage("notnight") { _, _, view -> assertFalse(dark(view)) }
        withPage("night") { screen, _, view ->
            assertTrue(dark(view))
            assertSame(view.context.theme, view.context.theme)
            // Only pages change. The app keeps its own theme.
            assertFalse(dark(View(screen.get())))
        }
    }

    @Test
    fun anOpenPageFollowsWithoutReplacingItsView() =
        withPage("notnight") { screen, adapter, view ->
            screen.get().setContentView(view)
            val notices = Notices(view).also(view::addView)
            for (on in listOf(true, false)) {
                val before = notices.count
                @Suppress("DEPRECATION")
                screen.get().resources.updateConfiguration(
                    screen.get().resources.configuration.withNight(on),
                    null,
                )
                screen.get().window.decorView.dispatchConfigurationChanged(
                    screen.get().resources.configuration
                )
                assertEquals(on, dark(view))
                assertTrue(notices.count > before)
                assertSame(view, adapter.attach(screen.get()))
            }
        }

    @Test
    fun aParkedPageHearsAboutAChangeOnceUntilItCloses() =
        withPage("notnight") { screen, adapter, view ->
            val app = screen.get().application
            val notices = Notices(view).also(view::addView)
            fun change(on: Boolean) {
                val next = app.resources.configuration.withNight(on)
                @Suppress("DEPRECATION") app.resources.updateConfiguration(next, null)
                app.onConfigurationChanged(next)
            }
            adapter.release(view)
            change(true)
            assertEquals(1, notices.count)
            assertTrue(dark(view))
            change(false)
            assertEquals(2, notices.count)
            assertFalse(dark(view))
            // Android tells a view in a window by itself.
            screen.get().setContentView(view)
            change(true)
            assertEquals(2, notices.count)
            adapter.close()
            change(false)
            assertEquals(2, notices.count)
        }

    @Test
    fun geckoFollowsTheSystemAndNotALook() {
        assertEquals(GeckoRuntimeSettings.COLOR_SCHEME_SYSTEM, geckoSettings().preferredColorScheme)
    }

    @Test
    @Config(application = StorageTestApplication::class)
    fun previewStaysOpenThroughAChange() {
        val link = Intent(Intent.ACTION_VIEW, Uri.parse("https://docs.test/first"))
        val screen = Robolectric.buildActivity(PreviewActivity::class.java, link).setup()
        val original = screen.get()
        screen.configurationChange(original.resources.configuration.withNight(true))
        assertSame(original, screen.get())
        assertFalse(original.isFinishing || original.isDestroyed)
        screen.pause().stop().destroy()
    }
}
