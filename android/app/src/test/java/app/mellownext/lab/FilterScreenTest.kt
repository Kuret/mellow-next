package app.mellownext.lab

import android.content.Context
import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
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

internal const val FOLDED = "w412dp-h880dp-xhdpi"
internal const val UNFOLDED = "w841dp-h701dp-xhdpi"

private class QuietPage : NativePage {
    var reloads = 0

    override fun attach(context: Context) = View(context)

    override fun release(view: View) = Unit

    override fun present(visible: Boolean, focused: Boolean) = Unit

    override fun go(url: String) = Unit

    override fun stop() = Unit

    override fun reload() {
        reloads++
    }

    override fun back() = Unit

    override fun forward() = Unit

    override fun find(text: String, backward: Boolean) = Unit

    override fun close() = Unit
}

private fun list(
    id: String,
    group: String,
    name: String,
    on: Boolean,
    rules: Int,
    updated: Long? = null,
    error: String? = null,
) =
    FilterList(
        id,
        group,
        name,
        "https://lists.example/$id.txt",
        "https://lists.example/",
        on,
        group == "BuiltIn",
        rules.toUInt(),
        updated,
        false,
        error,
        null,
    )

@RunWith(BrowserTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = FOLDED)
class FilterScreenTest {
    @get:Rule val compose = createEmptyComposeRule()
    @get:Rule val folder = TemporaryFolder()

    private val now = System.currentTimeMillis() / 1000
    private val rules =
        TestFilters().apply {
            lists =
                listOf(
                    list("ubo-ads", "BuiltIn", "uBlock filters", true, 38_412, now - 4000),
                    list("ubo-badware", "BuiltIn", "Badware risks", true, 6_120, now - 4000),
                    list("easylist", "Ads", "EasyList", true, 84_210),
                    list("easyprivacy", "Privacy", "EasyPrivacy", true, 53_940, now - 200_000),
                    list(
                        "urlhaus",
                        "Malware",
                        "Malicious URL Blocklist",
                        true,
                        0,
                        null,
                        "Couldn’t reach the server. Check your connection and try again.",
                    ),
                    list("easylist-cookies", "Cookies", "EasyList Cookie Notices", false, 0),
                    list("ubo-cookies", "Cookies", "uBlock Cookie Notices", false, 0),
                    list("adguard-dutch", "Regional", "AdGuard Dutch", true, 3_204, now - 90_000),
                    list("mine", CUSTOM, "Lake house list", true, 412, now - 7200),
                )
            rules = "||banner.example^\nshop.example##.promo"
            sites["krant.example" to false] = false
            sites["play.video.example" to true] = false
        }
    private val page = QuietPage()

    private fun window(
        theme: String = "Mist",
        address: String = "https://shop.example.nl/cart",
        test: BrowserState.() -> Unit,
    ) {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Session.open(folder.newFolder().path, null).use { core ->
            val state = BrowserState(core)
            state.filters = rules.opened()
            val tab = core.openUrl("", address)
            try {
                state.preferences { it.copy(appearance = theme) }
                state.observe()
                state.select(tab.id)
                runBlocking { state.drain() }
                screen.get().setContent {
                    MellowTheme(theme) {
                        MobileWindow(
                            state,
                            MobileActions(factory = { page }),
                            Modifier.fillMaxSize(),
                        )
                    }
                }
                compose.runOnIdle {
                    val live = state.current!!
                    live.committed(address, true)
                    live.finished(true)
                    live.filter.report(
                        true,
                        23,
                        listOf(
                            FilterHit("ads.example.com", "Script", 14),
                            FilterHit("metrics.example.net", "Fetch", 7),
                            FilterHit("pixel.example.org", "Image", 2),
                        ),
                    )
                }
                state.test()
            } finally {
                screen.pause().stop().destroy()
                state.close()
            }
        }
    }

    private fun see(text: String, substring: Boolean = false) =
        compose.waitUntil(5_000) {
            compose
                .onAllNodesWithText(text, substring)
                .fetchSemanticsNodes(atLeastOneRootRequired = false)
                .isNotEmpty()
        }

    private fun tap(text: String) {
        see(text)
        compose.onNodeWithText(text).performScrollTo().performClick()
    }

    private fun screens(theme: String, name: String) =
        window(theme) {
            fun shot(card: Card, id: String = "", wait: String) {
                compose.runOnIdle { if (id.isEmpty()) show(card) else show(card, id) }
                see(wait, substring = true)
                compose.onRoot().saveScreen("filters-$name-${card.name.lowercase()}$id")
            }
            shot(Card.Shield, wait = "Blocking on for")
            shot(Card.Blocked, wait = "ads.example.com")
            shot(Card.Blocking, wait = "Block ads and trackers")
            shot(Card.BlockingGroup, "BuiltIn", "uBlock filters")
            shot(Card.BlockingGroup, "Malware", "Couldn’t reach")
            shot(Card.BlockingSites, wait = "krant.example")
            shot(Card.SpaceBlocking, wait = "Follow")
            shot(Card.CookieLists, wait = "Not now")
            shot(Card.Rules, wait = "Allow trusted rules")
            shot(Card.AddList, wait = "Check list")
            compose.runOnIdle { dismiss() }
            compose.runOnIdle { current!!.filter.stopped = "https://bad.example/install" }
            see(STOPPED_TITLE)
            compose.onRoot().saveScreen("filters-$name-stopped")
        }

    @Test fun foldedLight() = screens("Mist", "folded-light")

    @Test fun foldedDark() = screens("Graphite", "folded-dark")

    @Test @Config(qualifiers = UNFOLDED) fun unfoldedLight() = screens("Mist", "unfolded-light")

    @Test @Config(qualifiers = UNFOLDED) fun unfoldedDark() = screens("Graphite", "unfolded-dark")

    @Test
    fun theSiteSwitchReloadsThePageAndCanBeUndone() = window {
        compose.runOnIdle { show(Card.Shield) }
        see("Blocking on for example.nl")
        see("Only for shop.example.nl")
        see("23 blocked on this page")
        tap("Site not working?")
        compose.runOnIdle { runBlocking { drain() } }
        see("Blocking off for example.nl")
        assertEquals(listOf("site example.nl false false"), rules.calls)
        assertEquals(1, page.reloads)
        tap("Turn back on")
        compose.runOnIdle { runBlocking { drain() } }
        see("Blocking on for example.nl")
        assertEquals("site example.nl false null", rules.calls.last())
        assertEquals(2, page.reloads)
        // Just this host. The rest of the site keeps blocking.
        tap("Only for shop.example.nl")
        compose.runOnIdle { runBlocking { drain() } }
        assertEquals("site shop.example.nl true false", rules.calls.last())
        see("Blocking on for example.nl")
    }

    @Test
    fun aChoiceForTheSiteAlsoClearsTheOneForItsHost() {
        val plain = SiteChoice("lake.test", "www.lake.test", true)
        fun edits(page: SiteChoice, exact: Boolean, on: Boolean, separate: Boolean = false) =
            siteEdits(page, usual = true, exact, on, separate)
        assertEquals(listOf(SiteEdit(false, false)), edits(plain, false, false))
        // Back to the setting above it: no entry is left.
        val off = plain.copy(on = false, siteOn = false)
        assertEquals(listOf(SiteEdit(false, null)), edits(off, false, true))
        val both = off.copy(on = true, hostOn = true)
        assertEquals(listOf(SiteEdit(true, null)), edits(both, false, false))
        assertEquals(listOf(SiteEdit(true, null)), edits(both, true, false))
        assertEquals(listOf(SiteEdit(true, true)), edits(off, true, true))
        // An isolated Space inherits an entry that it can only overrule.
        assertEquals(listOf(SiteEdit(false, true)), edits(off, false, true, separate = true))
    }

    @Test
    fun aSeparateSpaceShowsAndChangesOnlyItsOwnEntries() {
        rules.own += "play.video.example" to true
        for ((theme, size) in listOf("Mist" to "folded-light", "Graphite" to "folded-dark")) {
            val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            Session.open(folder.newFolder().path, null).use { root ->
                val core = root.createIsolated("Field")
                val state = BrowserState(core, profiles = false)
                state.filters = rules.opened()
                try {
                    screen.get().setContent {
                        MellowTheme(theme) {
                            MobileWindow(state, MobileActions(), Modifier.fillMaxSize())
                        }
                    }
                    compose.runOnIdle { state.show(Card.Blocking) }
                    see("This Space uses the lists and rules", substring = true)
                    see("My rules")
                    compose.onNodeWithText("Block ads and trackers").assertDoesNotExist()
                    compose.onNodeWithText("Update now").assertDoesNotExist()
                    compose.onNodeWithText("Add a list…").assertDoesNotExist()
                    compose.onRoot().saveScreen("filters-$size-onlyhere")
                    compose.runOnIdle { state.show(Card.BlockingSites) }
                    see("And its subdomains · Off in ordinary Spaces")
                    see("Turn on here")
                    see("Remove")
                    compose.onRoot().saveScreen("filters-$size-onlyheresites")
                } finally {
                    screen.pause().stop().destroy()
                    state.close()
                    core.close()
                }
            }
        }
    }

    @Test
    fun aListNeedsALookBeforeItIsAdded() = window {
        rules.offer = {
            FilterPreview(
                "https://lists.example/new.txt",
                "Harbour list",
                null,
                1_258_291uL,
                900u,
                120u,
                8u,
                3u,
                2u,
                listOf("||ad.example^", "##.banner"),
            )
        }
        compose.runOnIdle { show(Card.AddList) }
        see("Check list")
        compose.onNodeWithText("Check list").assertIsNotEnabled()
        compose
            .onNodeWithContentDescription("Address of the list")
            .performTextInput("https://lists.example/new.txt")
        tap("Check list")
        see("Harbour list")
        see("1,028 rules · 1.2 MB")
        see("3 rules work only if you trust this list")
        compose.onRoot().saveScreen("filters-preview")
        assertTrue(rules.calls.isEmpty())
        tap("Trusted")
        see("A trusted list can change cookies", substring = true)
        tap("Add as trusted list")
        compose.runOnIdle { runBlocking { drain() } }
        assertEquals(
            listOf("add https://lists.example/new.txt Harbour list true"),
            rules.calls,
        )
    }

    @Test
    fun aRuleWithAMistakeStaysInTheEditor() = window {
        rules.errors = listOf(RuleError(2u, "Unknown option."))
        compose.runOnIdle { show(Card.Rules) }
        see("Save")
        compose.onNodeWithText("Save").assertIsNotEnabled()
        val field = compose.onNodeWithContentDescription("My rules, one per line")
        field.performTextReplacement("||good.example^\n||bad.example^\$nope\n||fine.example^")
        compose.onNodeWithText("Save").performClick()
        see("Line 2: Unknown option.")
        assertEquals("||good.example^\n||fine.example^", rules.rules)
        field.assertTextContains("||bad.example^\$nope", substring = true)
        compose.onRoot().saveScreen("filters-rule-error")
        rules.errors = emptyList()
        field.performTextReplacement("||good.example^\n||bad.example^\n||fine.example^")
        compose.onNodeWithText("Line 2: Unknown option.").assertDoesNotExist()
        compose.onNodeWithText("Save").performClick()
        compose.waitUntil(5_000) { rules.rules.lines().size == 3 }
    }

    @Test
    fun switchesForListsAndSpacesReachTheCore() = window {
        compose.runOnIdle { show(Card.BlockingGroup, "Cookies") }
        tap("EasyList Cookie Notices")
        compose.runOnIdle { runBlocking { drain() } }
        compose.runOnIdle { show(Card.SpaceBlocking) }
        tap("Off")
        compose.runOnIdle { runBlocking { drain() } }
        compose.runOnIdle { show(Card.Blocking) }
        tap("Block ads and trackers")
        compose.runOnIdle { runBlocking { drain() } }
        tap("Update now")
        compose.runOnIdle { runBlocking { drain() } }
        assertEquals(
            listOf("list easylist-cookies true", "space false", "all false", "update true"),
            rules.calls,
        )
        assertEquals(0, page.reloads)
    }

    @Test
    fun aStoppedPageOpensOnlyAfterASecondQuestion() = window {
        var opened = 0
        compose.runOnIdle {
            current!!.filter.openStopped = { opened++ }
            current!!.filter.stopped = "https://bad.example/install"
        }
        see(STOPPED_TITLE)
        tap("Open anyway…")
        assertEquals(0, opened)
        tap("Cancel")
        tap("Open anyway…")
        tap("Open anyway")
        assertEquals(1, opened)
        tap("Cancel")
        tap("Back to the page")
        compose.onNodeWithText(STOPPED_TITLE).assertDoesNotExist()
    }

    @Test
    fun theNoteComesBeforeAnythingElse() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        var quit = 0
        val accepted = mutableStateOf(false)
        try {
            screen.get().setContent {
                MellowTheme("Mist") {
                    if (!accepted.value) FormerBlockerNote({ quit++ }) { accepted.value = true }
                }
            }
            compose.onRoot().saveScreen("filters-former")
            compose.onNodeWithText("Quit").performClick()
            assertEquals(1, quit)
            compose.onNodeWithText("Continue").performClick()
            compose.onNodeWithText("Continue").assertDoesNotExist()
        } finally {
            screen.pause().stop().destroy()
        }
    }
}
