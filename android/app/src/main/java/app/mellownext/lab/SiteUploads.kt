package app.mellownext.lab

import androidx.compose.runtime.*
import app.mellownext.core.siteOrigin
import java.io.File
import kotlinx.coroutines.*

internal enum class UploadStage {
    Request,
    Picking,
    Reading,
    Review,
}

internal class FileRequest(
    val origin: String,
    val address: String,
    val multiple: Boolean,
    val complete: (List<File>?) -> Unit,
) {
    var stage by mutableStateOf(UploadStage.Request)
    var copies: UploadCopies? = null
    var count = 0
}

// File requests are local to one renderer and one live document. A
// system picker may pause the activity. Its response is accepted only
// into the original review. Only Share can release that review.
internal class SiteUploads(private val page: MobileTab) {
    var current by mutableStateOf<FileRequest?>(null)
        private set

    private var gesture: Long? = null
    private val retained = mutableListOf<UploadCopies>()

    fun userGesture() {
        if (current == null && page.alive && page.hasCommit) gesture = System.nanoTime()
    }

    private fun eligible() =
        page.alive &&
            page.hasCommit &&
            page.sites != null &&
            page.visible &&
            page.fullscreen == null &&
            page.links.current == null &&
            page.focused &&
            page.failure == null &&
            !page.recovered &&
            !page.reviewingDevices &&
            page.questions.current == null &&
            page.downloads?.active == null

    fun offer(multiple: Boolean, complete: (List<File>?) -> Unit): FileRequest? {
        page.comparison?.refuse()
        if (page.comparison != null) return null
        val at = gesture ?: return null
        gesture = null
        if (!eligible() || current != null || System.nanoTime() - at !in 0L..5_000_000_000L)
            return null
        val origin = siteOrigin(page.url) ?: return null
        return FileRequest(origin, page.url, multiple, complete).also { current = it }
    }

    private fun active(request: FileRequest) =
        request === current &&
            page.alive &&
            page.hasCommit &&
            !page.recovered &&
            request.address == page.url &&
            page.failure == null

    fun choose(request: FileRequest): Boolean {
        if (!active(request) || !eligible() || request.stage != UploadStage.Request) return false
        request.stage = UploadStage.Picking
        return true
    }

    suspend fun read(
        request: FileRequest,
        count: Int,
        root: () -> File,
        open: (Int) -> OpenedFile,
    ): Boolean {
        if (!active(request) || request.stage != UploadStage.Picking) return false
        request.count = count
        request.stage = UploadStage.Reading
        var pending: UploadCopies? = null
        try {
            require(count in 1..uploadLimits.maxFiles.toInt() && (request.multiple || count == 1))
            require(count + retained.sumOf { it.entries.size } <= 64)
            val limit = uploadLimits.maxBytes.toLong() - retained.sumOf { it.size }
            withContext(Dispatchers.IO) { pending = copyForReview(root(), count, limit, open) }
            if (!active(request)) return false
            request.copies = pending
            pending = null
            request.stage = UploadStage.Review
            return true
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            return false
        } finally {
            pending?.discard()
            if (request.stage == UploadStage.Reading) cancel(request)
        }
    }

    fun share(request: FileRequest): Boolean {
        val copies = request.copies ?: return false
        if (request.stage != UploadStage.Review || !active(request) || !eligible()) return false
        current = null
        request.copies = null
        retained.add(copies)
        page.userInput()
        request.complete(copies.entries.map { it.file })
        return true
    }

    fun cancel(request: FileRequest? = current) {
        if (request == null || request !== current) return
        current = null
        request.copies?.discard()
        request.copies = null
        request.complete(null)
    }

    fun reset() {
        gesture = null
        cancel()
    }

    fun close() {
        reset()
        retained.forEach(UploadCopies::discard)
        retained.clear()
    }
}
