package app.mellownext.lab

import android.content.*
import android.content.pm.*
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.DocumentsContract
import java.io.File
import org.robolectric.Shadows.shadowOf
import org.robolectric.shadows.ShadowContentResolver

private class TestDocuments(val file: File, val mime: String) : ContentProvider() {
    override fun onCreate() = true

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        check(mode == "rw" && file.createNewFile())
        return ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_WRITE)
    }

    override fun getType(uri: Uri) = mime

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
internal fun documentDestination(app: Context, result: File, mime: String): Uri {
    val content = TestDocuments(result, mime)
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
