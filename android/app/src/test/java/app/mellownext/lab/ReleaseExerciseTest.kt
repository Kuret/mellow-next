package app.mellownext.lab

import android.app.Activity
import android.content.*
import android.content.pm.*
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.DocumentsContract
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import app.mellownext.core.Session
import app.mellownext.release.androidChannel
import java.io.File
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowBuild
import org.robolectric.shadows.ShadowContentResolver

// scripts/test-android-update.py supplies a one-use TLS mirror, two real signed
// APKs and their apksigner-verified certificate. Robolectric models the OS
// package catalogue and the Files app. The updater, UI and APK bytes are real.
@RunWith(BrowserTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w412dp-h880dp-mdpi")
class ReleaseExerciseTest {
    @get:Rule val compose = createEmptyComposeRule()
    @get:Rule val folder = TemporaryFolder()

    private fun metadata(version: Int, signature: ByteArray) =
        PackageInfo().apply {
            packageName = "app.mellownext"
            longVersionCode = version.toLong()
            signingInfo =
                SigningInfo().also { shadowOf(it).setSignatures(arrayOf(Signature(signature))) }
            applicationInfo =
                ApplicationInfo().apply {
                    packageName = "app.mellownext"
                    flags = ApplicationInfo.FLAG_DEBUGGABLE
                    minSdkVersion = 26
                    targetSdkVersion = 37
                }
        }

    private class Files(val file: File) : ContentProvider() {
        override fun onCreate() = true

        override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
            check(mode == "rw" && file.createNewFile())
            return ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_WRITE)
        }

        override fun getType(uri: Uri) = "application/vnd.android.package-archive"

        override fun query(
            uri: Uri,
            columns: Array<String>?,
            selection: String?,
            args: Array<String>?,
            order: String?,
        ) = error("Unexpected query")

        override fun delete(uri: Uri, selection: String?, args: Array<String>?) =
            error("Unexpected deletion")

        override fun insert(uri: Uri, values: ContentValues?) = error("Unexpected insertion")

        override fun update(
            uri: Uri,
            values: ContentValues?,
            selection: String?,
            args: Array<String>?,
        ) = error("Unexpected update")
    }

    @Suppress("DEPRECATION")
    private fun register(app: Context, result: File): Uri {
        val content = Files(result)
        val info =
            ProviderInfo().apply {
                name = content.javaClass.name
                authority = "mellow.test.documents"
                packageName = "mellow.test.files"
                exported = true
                grantUriPermissions = true
            }
        val pm = shadowOf(app.packageManager)
        pm.addOrUpdateProvider(info)
        pm.addResolveInfoForIntent(
            Intent(DocumentsContract.PROVIDER_INTERFACE),
            ResolveInfo().apply { providerInfo = info },
        )
        content.attachInfo(app, info)
        ShadowContentResolver.registerProviderInternal(info.authority, content)
        return DocumentsContract.buildDocumentUri(info.authority, "selected")
    }

    private fun waitFor(label: String) {
        try {
            compose.waitUntil(25_000) {
                compose
                    .onAllNodesWithText(label, substring = true)
                    .fetchSemanticsNodes()
                    .isNotEmpty()
            }
        } catch (failure: Throwable) {
            System.err.println(compose.onRoot().printToString(6))
            throw failure
        }
    }

    @Test
    fun signedApkFromSettingsToFiles() {
        val location = System.getProperty("mellow.releaseExercise")
        assumeTrue(location != null)
        val root = File(location!!)
        fun phase(name: String) = File(root, "phase").writeText(name)
        assertTrue(BuildConfig.RELEASE_UPDATES && BuildConfig.PREVIEW_RELEASE)
        val channel = requireNotNull(androidChannel())
        assertEquals(41, channel.installed)
        assertEquals("preview", channel.name)
        assertEquals(41, BuildConfig.VERSION_CODE)
        val screen = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = screen.get()
        val shadow = shadowOf(activity)
        val app = activity.applicationContext
        val pm = shadowOf(app.packageManager)
        val cert = File(root, "signer.der").readBytes()
        pm.installPackage(metadata(41, cert))
        ShadowBuild.setSupportedAbis(arrayOf("arm64-v8a"))
        val result = File(root, "saved.apk")
        val destination = register(app, result)
        val staging = File(app.cacheDir, "release-downloads")
        Session.open(folder.newFolder().path, null).use { core ->
            val state = core.collection()
            val initial = core.sidebar().rows
            try {
                state.home()
                state.show(Card.Settings)
                val actions = MobileActions(factory = { error("Unexpected page load") })
                activity.setContent {
                    MellowTheme("Dusk") { MobileWindow(state, actions, Modifier.fillMaxSize()) }
                }
                compose.onNodeWithText("Browser updates").performScrollTo().performClick()
                compose.onNodeWithText("Check for updates").assertIsDisplayed()
                compose.onRoot().saveScreen("update-before")
                assertFalse(File(root, "request").exists())
                phase("check")
                compose.onNodeWithText("Check for updates").performClick()
                waitFor("Download build 42")
                compose.onRoot().saveScreen("update-available")
                assertFalse(result.exists())
                phase("cancel")
                compose.onNodeWithText("Download build 42").performClick()
                compose.waitUntil(15_000) { staging.walk().any { it.isFile && it.length() > 0 } }
                compose.onNodeWithText("Cancel").performClick()
                waitFor("Check for updates")
                assertTrue(staging.list()!!.isEmpty())
                phase("retry")
                compose.onNodeWithText("Check for updates").performClick()
                waitFor("Download build 42")
                phase("download")
                compose.onNodeWithText("Download build 42").performClick()
                compose.waitUntil(15_000) { File(root, "transfer").exists() }
                val dir = staging.listFiles()!!.single()
                val path = File(dir, "preview-42-Mellow-Next-Personal.apk").canonicalPath
                pm.setPackageArchiveInfo(path, metadata(42, cert))
                File(root, "registered").writeText("ok")
                waitFor("Save APK")
                compose.onRoot().saveScreen("update-ready")
                assertNull(shadow.nextStartedActivityForResult)
                assertFalse(result.exists())
                phase("save")
                compose.onNodeWithText("Save APK…").performClick()
                val intent = shadow.nextStartedActivityForResult.intent
                assertEquals(Intent.ACTION_CREATE_DOCUMENT, intent.action)
                assertEquals("Mellow-Next-42.apk", intent.getStringExtra(Intent.EXTRA_TITLE))
                compose.runOnIdle {
                    shadow.receiveResult(intent, Activity.RESULT_OK, Intent().setData(destination))
                }
                waitFor("Build 42 saved")
                compose.onRoot().saveScreen("update-saved")
                assertTrue(staging.list()!!.isEmpty() && result.isFile)
                assertNull(shadow.nextStartedActivityForResult)
                assertEquals(Intent.ACTION_CREATE_DOCUMENT, shadow.nextStartedActivity.action)
                assertNull(shadow.nextStartedActivity)
                assertEquals(initial, core.sidebar().rows)
            } finally {
                screen.pause().stop().destroy()
                state.close()
            }
        }
    }
}
