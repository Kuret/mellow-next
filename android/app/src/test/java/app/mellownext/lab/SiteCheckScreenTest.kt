package app.mellownext.lab

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.material3.Text
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import app.mellownext.core.FilterOutcome.*
import app.mellownext.core.FilterReport
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(BrowserTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w412dp-h880dp-mdpi")
class SiteCheckScreenTest {
    @get:Rule val compose = createEmptyComposeRule()

    @Test
    fun aLocalRunCanStopWhileTheSecondGroupIsActive() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val checks = DeviceChecks()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        var pending: Job? = null
        try {
            screen.get().setContent {
                MellowTheme("Mist") {
                    CheckScreen(
                        checks,
                        start = {
                            pending = scope.launch {
                                checks.runLocal { kind ->
                                    if (kind == CheckKind.Forms) {
                                        checks.forms.run({ true }) { _, next ->
                                            next(app.mellownext.core.FormStatus.SUBMITTING)
                                            awaitCancellation()
                                        }
                                    } else checks.completeLocalCheck(kind)
                                }
                            }
                        },
                        stop = { pending?.cancel() },
                        copy = {},
                    )
                }
            }
            compose.onRoot().saveScreen("checks-overview")
            compose.onNodeWithText("Run four checks").assertIsDisplayed().performClick()
            compose.onNodeWithText("Form privacy · Checking", substring = true).assertExists()
            compose.onNodeWithText("Site data").assertIsNotEnabled()
            compose.onNodeWithText("Copy results").assertDoesNotExist()
            compose.onRoot().saveScreen("checks-progress")
            compose.onNodeWithText("Stop checks").performScrollTo().performClick()
            compose.onNodeWithText("Stopped").assertExists()
            compose.onNodeWithText("Site data · Passed", substring = true).assertExists()
            compose.onNodeWithText("Linked input · Stopped", substring = true).assertExists()
            compose.onNodeWithText("Copy results").performScrollTo().assertIsEnabled()
        } finally {
            scope.cancel()
            screen.pause().stop().destroy()
        }
    }

    @Test
    @Config(qualifiers = "w320dp-h570dp-mdpi")
    fun aLocalRunCollectsAllFourChecksOnASmallScreen() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val checks = DeviceChecks()
        var copied = ""
        try {
            screen.get().setContent {
                MellowTheme("Dusk") {
                    CheckScreen(
                        checks,
                        start = {
                            runBlocking { checks.runLocal { checks.completeLocalCheck(it) } }
                        },
                        stop = {},
                        copy = { copied = checks.report(35) },
                    )
                }
            }
            compose.onNodeWithText("Local checks").assertIsSelected()
            compose.onNodeWithText("Run four checks").performScrollTo().performClick()
            compose.onNodeWithText("Passed").assertExists()
            compose.onNodeWithText("Copy results").performScrollTo().performClick()
            compose.onNodeWithText("Results copied").assertExists()
            assertEquals(checks.report(35), copied)
            assertTrue(copied.contains("Form privacy"))
            compose.onRoot().saveScreen("checks-local")
            compose.onNodeWithText("Site data").performScrollTo().performClick()
            compose.onAllNodesWithText("Passed").assertCountEquals(2)
            compose.onNodeWithText("Local checks").performScrollTo().performClick()
            compose.onNodeWithText("Run again").performScrollTo().assertIsEnabled()
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun storageScreenCanStopThenCopyOnlyTheSecondReport() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val checks = DeviceChecks().apply { select(CheckKind.Sites) }
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        var attempt = 0
        var job: Job? = null
        var copied = ""
        try {
            screen.get().setContent {
                MellowTheme("Mist") {
                    CheckScreen(
                        checks,
                        start = {
                            attempt++
                            job = scope.launch {
                                checks.sites.run({ true }) { engine, next ->
                                    if (attempt == 1) {
                                        next(StorageProgress(StorageStep.Password, 162u))
                                        awaitCancellation()
                                    }
                                    if (engine == Engine.Gecko)
                                        next(StorageProgress(StorageStep.Last, 162u))
                                    else {
                                        next(StorageProgress(StorageStep.Separate, 158u))
                                        throw StorageFailure(StorageIssue.Crossed)
                                    }
                                }
                            }
                        },
                        stop = { job?.cancel() },
                        copy = { copied = checks.report(35) },
                    ) {
                        Text("Local page")
                    }
                }
            }
            compose.onRoot().saveScreen("checks-ready")
            compose.onNodeWithText("Copy results").assertDoesNotExist()
            compose
                .onNodeWithText("Run checks")
                .performScrollTo()
                .assertIsDisplayed()
                .performClick()
            compose.onNodeWithText("Visit 10 of 16", substring = true).assertExists()
            compose.onNodeWithText("Local page").assertExists()
            compose.onNodeWithText("Copy results").assertDoesNotExist()
            compose.onNodeWithText("Stop checks").performScrollTo().performClick()
            compose.onNodeWithText("Local page").assertDoesNotExist()
            compose.onAllNodesWithText("Stopped").assertCountEquals(2)
            compose.onNodeWithText("Run again").performScrollTo().performClick()
            compose.onNodeWithText("Passed").assertExists()
            compose.onNodeWithText("Failed").assertExists()
            compose.onNodeWithText(StorageIssue.Crossed.explanation).assertExists()
            compose.onNodeWithText("Copy results").performScrollTo().performClick()
            compose.onNodeWithText("Results copied").assertExists()
            compose.onRoot().saveScreen("checks-report")
            assertEquals(checks.report(35), copied)
            assertTrue(copied.contains("Chromium 158"))
            assertFalse(copied.contains("Stopped"))
        } finally {
            scope.cancel()
            screen.pause().stop().destroy()
        }
    }

    @Test
    @Config(qualifiers = "w320dp-h570dp-mdpi")
    fun switchingChecksKeepsOutcomesSeparate() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val checks = DeviceChecks()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        var attempt = 0
        var job: Job? = null
        var copied = ""
        try {
            screen.get().setContent {
                MellowTheme("Dusk") {
                    CheckScreen(
                        checks,
                        start = {
                            attempt++
                            job = scope.launch {
                                checks.gestures.run({ true }) { next ->
                                    for (stage in GestureStage.entries) {
                                        next(stage)
                                        if (attempt == 1 && stage == GestureStage.FirstField)
                                            awaitCancellation()
                                    }
                                }
                            }
                        },
                        stop = { job?.cancel() },
                        copy = { copied = checks.report(35) },
                    ) {
                        Text("Local pair")
                    }
                }
            }
            compose.onNodeWithText("Linked input").performClick().assertIsSelected()
            compose.onNodeWithText("Run checks").performScrollTo().performClick()
            compose.onNodeWithText("Site data").assertIsNotEnabled()
            compose
                .onNodeWithText(
                    "Step ${GestureStage.FirstField.ordinal + 1} of ${GestureStage.entries.size}",
                    substring = true,
                )
                .assertExists()
            compose.onNodeWithText("Local pair").assertExists()
            compose.onNodeWithText("Copy results").assertDoesNotExist()
            compose.onNodeWithText("Stop checks").performScrollTo().performClick()
            compose.onNodeWithText("Stopped").assertExists()
            compose.onNodeWithText("Run again").performScrollTo().performClick()
            compose.onNodeWithText("Passed").assertExists()
            compose.onNodeWithText("Copy results").performScrollTo().performClick()
            compose.onNodeWithText("Results copied").assertExists()
            assertTrue(copied.contains("Linked input"))
            assertTrue(copied.contains("Passed"))
            compose.onRoot().saveScreen("checks-input")
            compose.onNodeWithText("Site data").performScrollTo().performClick().assertIsSelected()
            compose.onNodeWithText("Copy results").assertDoesNotExist()
            compose.onAllNodesWithText("Ready").assertCountEquals(2)
            compose.onNodeWithText("Linked input").performClick()
            compose.onNodeWithText("Copy results").assertExists()
        } finally {
            scope.cancel()
            screen.pause().stop().destroy()
        }
    }

    @Test
    @Config(qualifiers = "w320dp-h570dp-mdpi")
    fun anUnavailableEngineIsNotAPassOnASmallScreen() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val checks = DeviceChecks().apply { select(CheckKind.Sites) }
            runBlocking {
                checks.sites.run({ it == Engine.Gecko }) { _, next ->
                    next(StorageProgress(StorageStep.Last, 162u))
                }
            }
            screen.get().setContent {
                MellowTheme("Dusk") { CheckScreen(checks, {}, {}, {}) }
            }
            compose.onAllNodesWithText("Passed").assertCountEquals(1)
            compose.onNodeWithText("Unavailable").assertExists()
            compose.onNodeWithText("Copy results").performScrollTo().assertIsDisplayed()
            compose.onRoot().saveScreen("checks-small")
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    @Config(qualifiers = "w320dp-h690dp-mdpi")
    fun signedFilteringRequiresRestartAndACleanControl() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val open = androidx.compose.runtime.mutableStateOf(DeviceChecks())
        var copied = ""
        try {
            screen.get().setContent {
                val checks = open.value
                MellowTheme("Mist") {
                    CheckScreen(
                        checks,
                        start = {
                            if (checks.closingTest)
                                open.value = DeviceChecks(filter = FilterPhase.Verify)
                            else
                                runBlocking {
                                    val first = checks.filters.phase == FilterPhase.Install
                                    checks.filters.run({
                                        if (first) FilterPhase.Close else FilterPhase.Install
                                    }) { phase, remove, _, record ->
                                        assertFalse(remove)
                                        if (phase == FilterPhase.Verify) {
                                            record(
                                                FilterSample(
                                                    FilterStep.First,
                                                    FilterReport(BLOCKED, BLOCKED, false),
                                                )
                                            )
                                            record(
                                                FilterSample(
                                                    FilterStep.Private,
                                                    FilterReport(ALLOWED, UNAVAILABLE, false),
                                                )
                                            )
                                            record(
                                                FilterSample(
                                                    FilterStep.Control,
                                                    FilterReport(ALLOWED, ALLOWED, false),
                                                )
                                            )
                                        }
                                    }
                                }
                        },
                        stop = {},
                        copy = { copied = checks.report(35) },
                    )
                }
            }
            compose.onNodeWithText("uBlock Origin").performClick().assertIsSelected()
            compose.onRoot().saveScreen("checks-filter")
            compose
                .onNodeWithText("Install uBlock Origin for this test")
                .performScrollTo()
                .performClick()
            compose.onNodeWithText("Site data").assertIsNotEnabled()
            compose.onNodeWithText("Copy results").assertDoesNotExist()
            compose.onNodeWithText("Remove test extension").assertExists()
            compose.onNodeWithText("Close Mellow Checks").performScrollTo().performClick()
            compose.onNodeWithText("uBlock Origin").assertIsSelected()
            compose.onNodeWithText("Check first page").performScrollTo().performClick()
            compose.onNodeWithText("After removal").assertExists()
            compose.onRoot().saveScreen("checks-filter-report")
            compose.onNodeWithText("Copy results").performScrollTo().performClick()
            assertTrue(copied.contains("First page after restart · Passed"))
            assertTrue(copied.contains("Service worker · unavailable"))
            assertTrue(copied.contains("After removal · Passed"))
            assertTrue(copied.contains(UBO_VERSION))
            compose.onNodeWithText("Site data").performScrollTo().assertIsEnabled().performClick()
            compose.onNodeWithText("Copy results").assertDoesNotExist()
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    @Config(qualifiers = "w320dp-h570dp-mdpi")
    fun aPreparedRestartHasNoPassingReportUntilTheNewProcessChecksAllVisits() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val open = androidx.compose.runtime.mutableStateOf(DeviceChecks())
        var copied = ""
        try {
            screen.get().setContent {
                val checks = open.value
                MellowTheme("Mist") {
                    CheckScreen(
                        checks,
                        start = {
                            if (checks.closingTest) open.value = DeviceChecks(RestartPhase.Verify)
                            else
                                runBlocking {
                                    checks.restart.run({ RestartPhase.Empty }) { phase, next ->
                                        for (engine in Engine.entries) for (step in
                                            restartVisits) next(
                                            RestartProgress(
                                                engine,
                                                step,
                                                if (engine == Engine.Gecko) 162u else 158u,
                                            )
                                        )
                                        if (phase == RestartPhase.Verify) RestartPhase.Empty
                                        else RestartPhase.Close
                                    }
                                }
                        },
                        stop = {},
                        copy = { copied = checks.report(35) },
                    )
                }
            }
            compose.onNodeWithText("Restart").performClick().assertIsSelected()
            compose.onNodeWithText("Save test data").performScrollTo().performClick()
            compose.onNodeWithText("Passed").assertDoesNotExist()
            compose.onNodeWithText("Saved").assertExists()
            compose.onNodeWithText("Copy results").assertDoesNotExist()
            compose.onNodeWithText("Close Mellow Checks").performScrollTo().assertIsDisplayed()
            compose.onRoot().saveScreen("checks-saved")
            compose.onNodeWithText("Close Mellow Checks").performClick()
            compose.onNodeWithText("Restart").assertIsSelected()
            compose.onNodeWithText("After restart").assertExists()
            compose.onNodeWithText("Check saved data").performScrollTo().performClick()
            compose.onNodeWithText("Passed").assertExists()
            compose.onNodeWithText("Copy results").performScrollTo().performClick()
            assertTrue(copied.contains("GeckoView 162 + Chromium 158"))
            compose.onRoot().saveScreen("checks-restarted")
            compose.onNodeWithText("Site data").performScrollTo().performClick()
            compose.onNodeWithText("Copy results").assertDoesNotExist()
        } finally {
            screen.pause().stop().destroy()
        }
    }

    @Test
    fun webViewCheckReportsWhichRequestsGotThrough() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val checks = DeviceChecks()
        var copied = ""
        try {
            screen.get().setContent {
                MellowTheme("Dusk") {
                    CheckScreen(
                        checks,
                        start = {
                            runBlocking {
                                checks.webView.run({ true }) {
                                    measure(WebViewStore.Shared) {
                                        FilterReport(REDIRECT_ALLOWED, BLOCKED, false)
                                    }
                                    measure(WebViewStore.Isolated) {
                                        FilterReport(BLOCKED, DIRECT_ALLOWED, false)
                                    }
                                }
                            }
                        },
                        stop = {},
                        copy = { copied = checks.report(35) },
                    )
                }
            }
            compose.onNodeWithText("WebView blocking").performClick().assertIsSelected()
            compose.onNodeWithText("Run checks").performScrollTo().performClick()
            compose.onNodeWithText("Ordinary Space").assertExists()
            compose.onNodeWithText("Isolated Space").assertExists()
            compose.onAllNodesWithText("Failed").assertCountEquals(3)
            compose.onNodeWithText("Copy results").performScrollTo().performClick()
            assertTrue(copied.contains("Scripts · only the redirected request got through"))
            assertTrue(copied.contains("Service worker · only the direct request got through"))
            assertFalse(copied.contains("uBlock Origin"))
            compose.onRoot().saveScreen("checks-webview")
        } finally {
            screen.pause().stop().destroy()
        }
    }
}
