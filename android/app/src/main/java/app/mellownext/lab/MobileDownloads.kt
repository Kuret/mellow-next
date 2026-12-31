package app.mellownext.lab

import android.content.Context
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.DocumentsContract
import androidx.compose.runtime.*
import androidx.core.net.toUri
import androidx.webkit.URLUtilCompat
import app.mellownext.core.DownloadDetails
import app.mellownext.core.downloadDetails
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.*
import org.mozilla.geckoview.WebResponse

private class FileTooLarge : IOException()

internal enum class SavePhase {
    Review,
    Choosing,
    Writing,
}

/** A response can be consumed once. A picker result only authorizes its own response. */
internal class OfferedFile(
    val page: MobileTab,
    val space: String,
    val details: DownloadDetails,
    val length: Long?,
    private val source: InputStream,
) {
    var phase by mutableStateOf(SavePhase.Review)
    var written by mutableLongStateOf(0L)
        private set

    private val closed = AtomicBoolean()

    fun close() {
        if (closed.compareAndSet(false, true)) runCatching { source.close() }
    }

    private fun checkOpen() {
        if (closed.get()) throw CancellationException("Download cancelled")
    }

    suspend fun copyTo(output: OutputStream) {
        val buffer = ByteArray(64 * 1024)
        val limit = details.maxBytes.toLong()
        var received = 0L
        while (true) {
            currentCoroutineContext().ensureActive()
            checkOpen()
            val n = source.read(buffer)
            checkOpen()
            if (n < 0) break
            if (n == 0) throw IOException()
            received += n
            if (received > limit) throw FileTooLarge()
            if (length != null && received > length) throw IOException()
            output.write(buffer, 0, n)
            if (received - written >= 256 * 1024) written = received
        }
        if (length != null && received != length) throw IOException()
        currentCoroutineContext().ensureActive()
        checkOpen()
        output.flush()
        written = received
    }
}

private fun parse(
    response: WebResponse,
    page: MobileTab,
    space: String,
    body: InputStream,
): OfferedFile? {
    if (response.statusCode != 200 || response.requestExternalApp) return null
    val headers = response.headers
    fun header(name: String) = headers.entries.firstOrNull { it.key.equals(name, true) }?.value
    val hint =
        header("Content-Disposition")
            ?.takeIf { it.length <= 4096 }
            ?.let {
                URLUtilCompat.getFilenameFromContentDisposition(it)
            } ?: response.uri.toUri().lastPathSegment.orEmpty()
    val info = downloadDetails(response.uri, hint) ?: return null
    val length =
        header("Content-Length")?.trim()?.let {
            val value = it.toLongOrNull() ?: return null
            if (value < 0) return null
            if (value > info.maxBytes.toLong()) throw FileTooLarge()
            // The channel may deliver decoded bytes while reporting wire length.
            value.takeIf { (header("Content-Encoding") ?: "identity").equals("identity", true) }
        }
    return OfferedFile(page, space, info, length, body)
}

/**
 * The document provider creates a new file. Refuse an unexpected existing file, and truncate our
 * own partial write on a failed or cancelled copy.
 */
internal suspend fun writeNewDocument(
    handle: ParcelFileDescriptor,
    copy: suspend (OutputStream) -> Unit,
) {
    ParcelFileDescriptor.AutoCloseOutputStream(handle).use { out ->
        val channel = out.channel
        if (channel.size() != 0L || channel.position() != 0L) throw IOException()
        try {
            copy(out)
            currentCoroutineContext().ensureActive()
            channel.force(true)
        } catch (error: Throwable) {
            runCatching { channel.truncate(0) }
            throw error
        }
    }
}

internal suspend fun writeNewDocument(
    context: Context,
    uri: Uri,
    copy: suspend (OutputStream) -> Unit,
) {
    require(uri.scheme == "content" && DocumentsContract.isDocumentUri(context, uri))
    val handle = context.contentResolver.openFileDescriptor(uri, "rw") ?: throw IOException()
    writeNewDocument(handle, copy)
}

internal suspend fun saveDocument(handle: ParcelFileDescriptor, file: OfferedFile) =
    writeNewDocument(handle, file::copyTo)

internal suspend fun saveDocument(context: Context, uri: Uri, file: OfferedFile) =
    writeNewDocument(context, uri, file::copyTo)

internal class MobileDownloads(
    private val state: BrowserState,
    private val io: CoroutineDispatcher,
) {
    var active by mutableStateOf<OfferedFile?>(null)
        private set

    private fun owns(page: MobileTab) =
        page.alive &&
            !page.recovered &&
            !state.protectedSpace &&
            !state.side.locked &&
            state.tabs[page.id] === page

    private fun eligible(page: MobileTab): Boolean {
        if (state.replacement === page) {
            page.failure = "This link returned a file."
            page.finished(false)
            return false
        }
        return owns(page) &&
            !page.reviewingDevices &&
            page.uploads.current == null &&
            state.foreground &&
            page.visible &&
            page.fullscreen == null &&
            page.links.current == null &&
            state.sheet == null &&
            !state.revealing
    }

    fun unavailable(page: MobileTab) {
        if (!eligible(page)) return
        page.finished(false)
        state.message =
            "Chromium can’t save this download. Press and hold the link, then choose “Open link in Gecko”."
    }

    fun offer(page: MobileTab, response: WebResponse) {
        val body = response.body ?: return
        var keep = false
        try {
            if (!eligible(page)) return
            page.finished(false)
            if (active != null) {
                state.message = "Finish or cancel the current download first."
                return
            }
            val file = parse(response, page, state.side.spaceId, body)
            if (file == null) {
                state.message = "This response can’t be saved."
                return
            }
            active = file
            keep = true
        } catch (_: FileTooLarge) {
            state.message = "This file exceeds the 512 MiB download limit."
        } catch (_: Exception) {
            state.message = "Couldn’t read the file details."
        } finally {
            if (!keep) runCatching { body.close() }
        }
    }

    fun cancel(file: OfferedFile? = active) {
        if (file == null || active !== file) return
        active = null
        file.close()
    }

    private fun interrupt(file: OfferedFile) {
        cancel(file)
        if (file.phase != SavePhase.Review && !state.side.locked && state.message == null)
            state.message = "The tab closed or changed before the file was saved."
    }

    fun release(page: MobileTab) {
        active?.takeIf { it.page === page }?.let(::interrupt)
    }

    // The chooser can outlive a sidebar change. A different pane can take
    // focus, and Essentials belong to all ordinary Spaces. A write that has
    // already started stays with its page until that page is released.
    fun refresh() {
        val file = active ?: return
        if (file.phase == SavePhase.Writing) return
        val side = state.side
        val id = file.page.id
        if (
            !owns(file.page) ||
                !(side.spaceId == file.space && side.rows.any { it.id == id } ||
                    side.essentials.any { it.id == id })
        )
            interrupt(file)
    }

    fun choose(file: OfferedFile): Boolean {
        refresh()
        if (
            active !== file ||
                file.phase != SavePhase.Review ||
                !owns(file.page) ||
                !state.foreground ||
                !file.page.visible
        )
            return false
        file.phase = SavePhase.Choosing
        return true
    }

    suspend fun save(file: OfferedFile, write: suspend (OfferedFile) -> Unit) {
        if (active !== file || file.phase != SavePhase.Choosing) return
        // The picker can return before the first foreground sidebar refresh.
        state.observe()
        refresh()
        if (active !== file || !owns(file.page)) {
            cancel(file)
            return
        }
        file.phase = SavePhase.Writing
        try {
            val message =
                try {
                    withContext(io) { write(file) }
                    "Download saved."
                } catch (cancel: CancellationException) {
                    throw cancel
                } catch (_: FileTooLarge) {
                    "This file exceeds the 512 MiB download limit."
                } catch (_: Exception) {
                    "Couldn’t save the download. Check the location and available space."
                }
            if (active === file && owns(file.page)) state.message = message
        } finally {
            cancel(file)
        }
    }
}
