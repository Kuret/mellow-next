package app.mellownext.lab

import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.os.Process
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import app.mellownext.core.uploadPolicy
import app.mellownext.core.validUploadName
import java.io.File
import java.io.InputStream
import java.nio.file.Files
import java.nio.file.StandardOpenOption
import java.util.concurrent.Executors
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive

internal val uploadLimits by lazy { uploadPolicy() }

// cacheDir belongs to the browser. The app process is the only one that
// constructs a picker. Discard files left by a previous process once,
// before this process can create its first review directory.
internal object UploadCache {
    private val cleanup = Executors.newSingleThreadExecutor()
    private var home: File? = null

    @Synchronized
    fun directory(context: Context): File {
        home
            ?.takeIf { it.isDirectory }
            ?.let {
                return it
            }
        val root = File(context.cacheDir, "reviewed")
        check(root.mkdirs() || root.isDirectory)
        root.listFiles()?.forEach(::remove)
        return root.also { home = it }
    }

    fun discard(folder: File) {
        cleanup.execute { remove(folder) }
    }

    fun remove(folder: File) {
        runCatching {
            // Files.walk does not follow symbolic links.
            Files.walk(folder.toPath()).use { paths ->
                paths.sorted(Comparator.reverseOrder()).forEach { Files.deleteIfExists(it) }
            }
        }
    }
}

internal class OpenedFile(val name: String, val size: Long, val source: InputStream)

internal class ReviewedFile(val file: File, val bytes: Long)

internal class UploadCopies(
    private val folder: File,
    val entries: List<ReviewedFile>,
) {
    val size = entries.sumOf { it.bytes }

    fun discard() = UploadCache.discard(folder)
}

// A returned URI is untrusted. Never interpret it as a path, request
// persistent rights, accept a tree or hand its grant to an engine.
internal fun openDocument(context: Context, uri: Uri): OpenedFile {
    val grant = Intent.FLAG_GRANT_READ_URI_PERMISSION
    check(uri.scheme == ContentResolver.SCHEME_CONTENT && uri.userInfo == null)
    val authority = requireNotNull(uri.authority)
    check(uri.fragment == null && !DocumentsContract.isTreeUri(uri))
    check(
        context.checkUriPermission(uri, Process.myPid(), Process.myUid(), grant) ==
            PackageManager.PERMISSION_GRANTED
    )
    @Suppress("DEPRECATION")
    val provider = requireNotNull(context.packageManager.resolveContentProvider(authority, 0))
    check(provider.applicationInfo.uid != Process.myUid())
    check(DocumentsContract.isDocumentUri(context, uri))
    val resolver = context.contentResolver
    val name =
        requireNotNull(resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null))
            .use {
                check(it.moveToFirst())
                requireNotNull(it.getString(it.getColumnIndexOrThrow(OpenableColumns.DISPLAY_NAME)))
            }
    check(name.length <= 200 && validUploadName(name))
    val handle = requireNotNull(resolver.openFileDescriptor(uri, "r"))
    try {
        // A pipe or directory has no stable byte count. Ask the descriptor
        // itself, never a provider-supplied size column.
        val size = handle.statSize
        check(size >= 0)
        return OpenedFile(name, size, ParcelFileDescriptor.AutoCloseInputStream(handle))
    } catch (e: Throwable) {
        handle.close()
        throw e
    }
}

// One fresh directory per item permits duplicate names. A filename can
// only be one checked component below that directory. The descriptor
// supplies the bytes exactly once. Review reads the resulting snapshots.
internal suspend fun copyForReview(
    root: File,
    count: Int,
    maxBytes: Long,
    open: (Int) -> OpenedFile,
): UploadCopies {
    require(count in 1..uploadLimits.maxFiles.toInt())
    require(maxBytes in 0..uploadLimits.maxBytes.toLong())
    val folder = Files.createTempDirectory(root.toPath(), "selection-")
    val entries = mutableListOf<ReviewedFile>()
    val buffer = ByteArray(128 * 1024)
    var room = maxBytes
    var done = false
    try {
        repeat(count) { index ->
            currentCoroutineContext().ensureActive()
            val item = open(index)
            item.source.use { source ->
                require(item.size in 0..room)
                require(item.name.length <= 200 && validUploadName(item.name))
                val directory = Files.createDirectory(folder.resolve(index.toString()))
                val path = directory.resolve(item.name)
                check(path.parent == directory && path.fileName.toString() == item.name)
                Files.newOutputStream(path, StandardOpenOption.CREATE_NEW, StandardOpenOption.WRITE)
                    .use { output ->
                        var left = item.size
                        while (left > 0) {
                            currentCoroutineContext().ensureActive()
                            val size =
                                source.read(buffer, 0, minOf(left, buffer.size.toLong()).toInt())
                            check(size > 0)
                            output.write(buffer, 0, size)
                            left -= size
                        }
                        check(source.read() == -1)
                    }
                check(path.toFile().setReadOnly())
                entries += ReviewedFile(path.toFile(), item.size)
                room -= item.size
            }
        }
        currentCoroutineContext().ensureActive()
        return UploadCopies(folder.toFile(), entries.toList()).also { done = true }
    } finally {
        buffer.fill(0)
        if (!done) UploadCache.remove(folder.toFile())
    }
}
