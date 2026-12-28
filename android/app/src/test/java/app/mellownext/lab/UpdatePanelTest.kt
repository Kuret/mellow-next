package app.mellownext.lab

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.ParcelFileDescriptor
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import androidx.compose.ui.unit.dp
import app.mellownext.release.AndroidPackage
import app.mellownext.release.AndroidUpdateInterface
import java.io.File
import java.security.MessageDigest
import java.util.concurrent.atomic.AtomicInteger
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(BrowserTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w412dp-h880dp-mdpi")
class UpdatePanelTest {
    @get:Rule val compose = createEmptyComposeRule()
    @get:Rule val folder = TemporaryFolder()

    private val checks = AtomicInteger()
    private val downloads = AtomicInteger()
    private val bytes = ByteArray(10001) { (it % 245).toByte() }
    private val sha =
        MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }

    private inner class Client : AndroidUpdateInterface {
        override fun check(): AndroidPackage {
            checks.incrementAndGet()
            return AndroidPackage(42, bytes.size.toLong(), sha)
        }

        override fun stage(approved: AndroidPackage, directory: String): String {
            downloads.incrementAndGet()
            return File(directory, "release.apk").apply { writeBytes(bytes) }.path
        }

        override fun percent(): UByte = 0u

        override fun cancel() = Unit
    }

    @Test
    fun oneSaveNeedsThreeApprovalsAndNeverRequestsInstallation() {
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = screen.get()
        val shadow = shadowOf(activity)
        val output = folder.newFile()
        val destination = Uri.parse("content://documents/selected")
        lateinit var flow: MobileUpdates
        try {
            activity.setContent {
                val scope = rememberCoroutineScope()
                flow = remember {
                    MobileUpdates(
                        activity,
                        scope,
                        41,
                        { Client() },
                        { _, f -> assertArrayEquals(bytes, f.readBytes()) },
                        { apk, f, uri ->
                            assertEquals(destination, uri)
                            writeNewDocument(
                                ParcelFileDescriptor.open(
                                    output,
                                    ParcelFileDescriptor.MODE_READ_WRITE,
                                )
                            ) {
                                apk.export(f, it)
                            }
                        },
                    )
                }
                MellowTheme("Dusk") {
                    Column(
                        Modifier.fillMaxWidth().background(LocalShades.current.panel).padding(10.dp)
                    ) {
                        UpdatePanel(flow) {}
                    }
                }
            }
            compose.onNodeWithText("Check for updates").assertIsDisplayed()
            assertEquals(0, checks.get())
            assertNull(shadow.nextStartedActivityForResult)
            compose.onNodeWithText("Check for updates").performClick()
            compose.waitUntil(5000) { flow.step == UpdateStep.Available }
            assertEquals(1, checks.get())
            assertEquals(0, downloads.get())
            compose.onNodeWithText("Download build 42").performClick()
            compose.waitUntil(5000) { flow.step == UpdateStep.Ready }
            assertEquals(1, downloads.get())
            assertNull(shadow.nextStartedActivityForResult)
            repeat(2) { attempt ->
                compose.onNodeWithText("Save APK…").performClick()
                val intent = shadow.nextStartedActivityForResult.intent
                assertEquals(Intent.ACTION_CREATE_DOCUMENT, intent.action)
                assertEquals("application/vnd.android.package-archive", intent.type)
                assertEquals("Mellow-Next-42.apk", intent.getStringExtra(Intent.EXTRA_TITLE))
                assertNull(intent.data)
                assertNull(intent.clipData)
                assertEquals(0, output.length())
                compose.runOnIdle {
                    if (attempt == 0)
                        shadow.receiveResult(intent, Activity.RESULT_CANCELED, Intent())
                    else
                        shadow.receiveResult(
                            intent,
                            Activity.RESULT_OK,
                            Intent().setData(destination),
                        )
                }
            }
            compose.waitUntil(5000) { flow.step == UpdateStep.Saved }
            assertEquals(1, downloads.get())
            assertArrayEquals(bytes, output.readBytes())
            assertNull(shadow.nextStartedActivityForResult)
            // Robolectric also records both picker launches in its general intent queue.
            repeat(2) {
                assertEquals(Intent.ACTION_CREATE_DOCUMENT, shadow.nextStartedActivity.action)
            }
            assertNull(shadow.nextStartedActivity)
        } finally {
            screen.pause().stop().destroy()
        }
    }
}
