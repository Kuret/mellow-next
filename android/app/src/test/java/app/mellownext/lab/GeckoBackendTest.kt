package app.mellownext.lab

import app.mellownext.core.Session
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.mozilla.geckoview.GeckoView
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(BrowserTestRunner::class)
@Config(sdk = [35])
class GeckoBackendTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun only_an_ordinary_visible_page_can_leave_the_window() {
        Session.open(folder.root.absolutePath, null).use { core ->
            core.openUrl("", "https://lake.example/")
            val store = MobileSites(core.mobileSiteId())
            fun tab(
                sites: MobileSites? = store,
                context: String? = null,
                partition: MobilePartition? = null,
                comparison: ComparisonChannel? = null,
            ) =
                MobileTab(
                    core.sidebar().rows.single(),
                    Engine.Gecko,
                    { _, _ -> },
                    { _, _ -> },
                    sites,
                    privateContext = context,
                    partition = partition,
                    comparison = comparison,
                )
            val ordinary = tab()
            assertEquals(GeckoView.BACKEND_TEXTURE_VIEW, ordinary.geckoBackend(false))
            assertEquals(GeckoView.BACKEND_SURFACE_VIEW, ordinary.geckoBackend(true))
            assertEquals(GeckoView.BACKEND_SURFACE_VIEW, ordinary.geckoBackend(true, 31))
            assertEquals(GeckoView.BACKEND_TEXTURE_VIEW, ordinary.geckoBackend(true, 30))
            ordinary.behind = true
            val isolated = MobilePartition("private", store)
            for (page in
                listOf(
                    ordinary,
                    tab(sites = null, context = "protected"),
                    tab(sites = null, context = isolated.context, partition = isolated),
                    tab(comparison = ComparisonChannel(object : ComparisonEvents {})),
                )) assertEquals(GeckoView.BACKEND_TEXTURE_VIEW, page.geckoBackend(true))
        }
    }

    @Test
    fun the_choice_stays_with_this_device() {
        val context = RuntimeEnvironment.getApplication()
        val open = { BrowserProfiles(context, AndroidStorage()) }
        assertEquals(FASTER_GECKO, open().fasterGecko)
        for (choice in listOf(!FASTER_GECKO, FASTER_GECKO)) {
            open().fasterGecko = choice
            assertEquals(choice, open().fasterGecko)
        }
    }
}
