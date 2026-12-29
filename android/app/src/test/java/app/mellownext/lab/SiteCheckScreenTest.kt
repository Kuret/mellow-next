package app.mellownext.lab

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.material3.Text
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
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
    fun storageScreenCanStopThenCopyOnlyTheSecondReport() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val checks = SiteChecks()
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
                                checks.run({ true }) { engine, next ->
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
            compose.onNodeWithText("Run checks").assertIsDisplayed().performClick()
            compose.onNodeWithText("Visit 10 of 16", substring = true).assertExists()
            compose.onNodeWithText("Local page").assertExists()
            compose.onNodeWithText("Copy results").assertDoesNotExist()
            compose.onNodeWithText("Stop checks").performClick()
            compose.onNodeWithText("Local page").assertDoesNotExist()
            compose.onAllNodesWithText("Stopped").assertCountEquals(2)
            compose.onNodeWithText("Run again").performClick()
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
    fun anUnavailableEngineIsNotAPassOnASmallScreen() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val checks = SiteChecks()
            runBlocking {
                checks.run({ it == Engine.Gecko }) { _, next ->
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
}
