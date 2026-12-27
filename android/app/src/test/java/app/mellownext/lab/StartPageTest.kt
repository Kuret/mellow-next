package app.mellownext.lab

import android.graphics.Bitmap
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import java.io.File
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

internal fun SemanticsNodeInteraction.saveScreen(name: String) {
    val dir = System.getProperty("mellow.screens") ?: return
    File(dir).mkdirs()
    val frame = captureToImage().asAndroidBitmap()
    File(dir, "phone-$name.png").outputStream().use {
        assertTrue(frame.compress(Bitmap.CompressFormat.PNG, 100, it))
    }
}

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w412dp-h880dp-mdpi")
class StartPageTest {
    @get:Rule val compose = createEmptyComposeRule()

    @Test
    fun startPageActions() {
        var opened = 0
        var customized = 0
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        screen.get().setContent {
            MellowTheme("Dusk") {
                StartPage(true, { opened++ }, { customized++ })
            }
        }
        compose.onRoot().saveScreen("home")
        compose.onNodeWithText("Search or enter an address").assertIsDisplayed().performClick()
        compose.onNodeWithContentDescription("Customize").performClick()
        compose.runOnIdle {
            assertEquals(1, opened)
            assertEquals(1, customized)
        }
        screen.pause().stop().destroy()
    }

    @Test
    fun themesChooseReadablePairs() {
        for (dark in listOf(false, true)) for (choice in looks) {
            val p = palette(choice, dark)
            for (paint in listOf(p.ink, p.sub, p.accent, p.error)) for (ground in
                listOf(p.top, p.bottom, p.panel)) {
                val a = paint.luminance() + .05f
                val b = ground.luminance() + .05f
                val ratio = maxOf(a / b, b / a)
                assertTrue("$choice has only $ratio contrast", ratio >= 4.5f)
            }
            if (choice == "System") assertEquals(dark, p.dark)
        }
    }
}
