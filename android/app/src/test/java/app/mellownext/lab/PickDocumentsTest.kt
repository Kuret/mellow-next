package app.mellownext.lab

import android.app.Activity
import android.content.*
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import android.content.pm.ProviderInfo
import android.content.pm.ResolveInfo
import android.database.MatrixCursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.os.Process
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import androidx.test.core.app.ApplicationProvider
import java.io.File
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowContentResolver

@RunWith(BrowserTestRunner::class)
@Config(sdk = [35])
class PickDocumentsTest {
    @get:Rule val folder = TemporaryFolder()
    private val app: Context = ApplicationProvider.getApplicationContext()
    private val authority = "test.mellow.documents"
    private val uri = DocumentsContract.buildDocumentUri(authority, "one")

    @Test
    fun incomingResultsAreBoundedAndNeverSupplyAnotherIntent() {
        val contract = PickDocuments()
        val selected = Intent().setData(uri)
        assertNull(contract.parseResult(Activity.RESULT_CANCELED, selected))
        assertEquals(listOf(uri), contract.parseResult(Activity.RESULT_OK, selected))
        val clips = ClipData.newRawUri("test", uri)
        selected.clipData = clips
        clips.addItem(ClipData.Item(uri))
        assertEquals(listOf(uri, uri), contract.parseResult(Activity.RESULT_OK, selected))
        clips.addItem(ClipData.Item(Intent(Intent.ACTION_VIEW)))
        assertTrue(contract.parseResult(Activity.RESULT_OK, selected)!!.isEmpty())
        repeat(24) { clips.addItem(ClipData.Item(uri)) }
        assertTrue(contract.parseResult(Activity.RESULT_OK, selected)!!.isEmpty())
    }

    private class Files(val file: File) : ContentProvider() {
        var name = "Morning ☁.txt"
        var opens = 0

        override fun onCreate() = true

        override fun query(
            uri: Uri,
            projection: Array<String>?,
            selection: String?,
            args: Array<String>?,
            sort: String?,
        ) = MatrixCursor(arrayOf(OpenableColumns.DISPLAY_NAME)).apply { addRow(arrayOf<Any>(name)) }

        override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
            check(mode == "r")
            opens++
            return ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
        }

        override fun getType(uri: Uri) = "text/plain"

        override fun delete(uri: Uri, selection: String?, args: Array<String>?): Int =
            error("never delete")

        override fun insert(uri: Uri, values: ContentValues?): Uri = error("never insert")

        override fun update(
            uri: Uri,
            values: ContentValues?,
            selection: String?,
            args: Array<String>?,
        ): Int = error("never update")
    }

    @Suppress("DEPRECATION")
    @Test
    fun explicitSystemGrantIsRequiredForADocumentFromAnotherApp() {
        val file = folder.newFile()
        file.writeText("test")
        val provider = Files(file)
        val info =
            ProviderInfo().apply {
                name = provider.javaClass.name
                authority = this@PickDocumentsTest.authority
                packageName = "test.mellow.picker"
                exported = true
                grantUriPermissions = true
                applicationInfo =
                    ApplicationInfo().also {
                        it.uid = Process.myUid() + 100
                        it.packageName = packageName
                    }
            }
        val pm = shadowOf(app.packageManager)
        pm.addOrUpdateProvider(info)
        pm.addResolveInfoForIntent(
            Intent(DocumentsContract.PROVIDER_INTERFACE),
            ResolveInfo().apply { providerInfo = info },
        )
        provider.attachInfo(app, info)
        ShadowContentResolver.registerProviderInternal(authority, provider)
        var granted = false
        val context =
            object : ContextWrapper(app) {
                override fun checkUriPermission(
                    address: Uri,
                    pid: Int,
                    uid: Int,
                    modeFlags: Int,
                ): Int {
                    check(pid == Process.myPid() && uid == Process.myUid())
                    check(modeFlags == Intent.FLAG_GRANT_READ_URI_PERMISSION)
                    return if (granted && address == uri) PackageManager.PERMISSION_GRANTED
                    else PackageManager.PERMISSION_DENIED
                }
            }
        fun refused(address: Uri) =
            assertTrue(runCatching { openDocument(context, address) }.isFailure)
        refused(uri)
        granted = true
        refused(Uri.fromFile(file))
        refused(DocumentsContract.buildTreeDocumentUri(authority, "one"))
        refused(Uri.parse("content://10@$authority/document/one"))
        provider.name = "../secret"
        refused(uri)
        assertEquals(0, provider.opens)
        provider.name = "Snow.txt"
        val source = openDocument(context, uri)
        assertEquals("Snow.txt", source.name)
        assertEquals(4L, source.size)
        assertEquals("test", source.source.bufferedReader().use { it.readText() })
        assertEquals(1, provider.opens)
    }

    @Test
    fun zenPickerAcceptsOneOrTwoExplicitContentUrisAndRejectsInvalidOnes() {
        val first = DocumentsContract.buildDocumentUri(authority, "sidebar")
        val second = DocumentsContract.buildDocumentUri(authority, "open")
        val third = DocumentsContract.buildDocumentUri(authority, "extra")

        val multi = PickZenDocuments(ZEN_MAX_FILES)
        val multiIntent = multi.createIntent(app, Unit)
        assertEquals(Intent.ACTION_OPEN_DOCUMENT, multiIntent.action)
        assertTrue(multiIntent.hasCategory(Intent.CATEGORY_OPENABLE))
        assertTrue(multiIntent.getBooleanExtra(Intent.EXTRA_ALLOW_MULTIPLE, false))
        assertNull(multi.parseResult(Activity.RESULT_CANCELED, Intent().setData(first)))
        assertEquals(
            ZenPick.Selected(listOf(first)),
            multi.parseResult(Activity.RESULT_OK, Intent().setData(first)),
        )

        val pair =
            Intent().apply {
                clipData =
                    ClipData.newRawUri("zen", first).apply { addItem(ClipData.Item(second)) }
            }
        assertEquals(
            ZenPick.Selected(listOf(first, second)),
            multi.parseResult(Activity.RESULT_OK, pair),
        )

        val duplicate =
            Intent().apply {
                clipData =
                    ClipData.newRawUri("zen", first).apply { addItem(ClipData.Item(first)) }
            }
        assertEquals(
            ZenPick.Rejected(ZEN_MISMATCH_MESSAGE),
            multi.parseResult(Activity.RESULT_OK, duplicate),
        )

        val tooMany =
            Intent().apply {
                clipData =
                    ClipData.newRawUri("zen", first).apply {
                        addItem(ClipData.Item(second))
                        addItem(ClipData.Item(third))
                    }
            }
        assertEquals(
            ZenPick.Rejected(ZEN_TOO_MANY_MESSAGE),
            multi.parseResult(Activity.RESULT_OK, tooMany),
        )

        val withIntentItem =
            Intent().apply {
                clipData =
                    ClipData.newRawUri("zen", first).apply {
                        addItem(ClipData.Item(Intent(Intent.ACTION_VIEW)))
                    }
            }
        assertTrue(multi.parseResult(Activity.RESULT_OK, withIntentItem) is ZenPick.Rejected)

        for (bad in
            listOf(
                Uri.parse("file:///tmp/zen-sessions.jsonlz4"),
                DocumentsContract.buildTreeDocumentUri(authority, "folder"),
                Uri.parse("content://10@$authority/document/sidebar"),
                Uri.parse("content://$authority/document/sidebar#frag"),
            )) {
            assertTrue(
                "Expected rejection for $bad",
                multi.parseResult(Activity.RESULT_OK, Intent().setData(bad)) is ZenPick.Rejected,
            )
        }
        assertTrue(multi.parseResult(Activity.RESULT_OK, Intent()) is ZenPick.Rejected)

        val single = PickZenDocuments(1)
        val singleIntent = single.createIntent(app, Unit)
        assertFalse(singleIntent.getBooleanExtra(Intent.EXTRA_ALLOW_MULTIPLE, false))
        assertEquals(
            ZenPick.Rejected(ZEN_SINGLE_FILE_MESSAGE),
            single.parseResult(Activity.RESULT_OK, pair),
        )
        assertEquals(
            ZenPick.Selected(listOf(second)),
            single.parseResult(Activity.RESULT_OK, Intent().setData(second)),
        )
    }
}
