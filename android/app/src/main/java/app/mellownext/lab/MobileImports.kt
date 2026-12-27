package app.mellownext.lab

import android.content.ContentResolver
import android.net.Uri
import androidx.compose.runtime.*
import app.mellownext.core.*
import java.io.InputStream
import kotlinx.coroutines.*

/** Read a document-provider stream without trusting available(), a declared size or a file name. */
internal fun readZenBytes(input: InputStream, limit: Int = zenFileLimit().toInt()): ByteArray {
    require(limit in 1 until Int.MAX_VALUE)
    var buffer = ByteArray(minOf(limit + 1, 8192))
    var used = 0
    try {
        while (used <= limit) {
            if (used == buffer.size) {
                val previous = buffer
                buffer = previous.copyOf(minOf(previous.size * 2, limit + 1))
                previous.fill(0)
            }
            val read = input.read(buffer, used, buffer.size - used)
            if (read < 0) return buffer.copyOf(used)
            require(read > 0)
            used += read
        }
        throw LabException.ZenSize("Choose a Zen snapshot up to 32 MB.")
    } finally {
        buffer.fill(0)
    }
}

internal class MobileImports(
    private val state: BrowserState,
    private val io: CoroutineDispatcher,
    private val queue: (suspend () -> Unit) -> Unit,
) {
    var report by mutableStateOf<ZenReport?>(null)
        private set

    var copy by mutableStateOf<Sidebar?>(null)
        private set

    var saving by mutableStateOf(false)
        private set

    var selecting by mutableStateOf(false)
        private set

    @Volatile private var generation = 0L
    private val reader = Any()
    val showing
        get() = state.sheet?.card == Card.ImportZen || state.sheet?.card == Card.BeforeImport

    private var document: Uri? = null
    val canProtect
        get() = document != null && !state.separate && !saving && report?.protectedNote != null

    fun takeForProtected(): Uri? {
        if (!canProtect || !showing || state.side.locked) return null
        val uri = document
        state.dismiss()
        return uri
    }

    fun clear() {
        document = null
        generation++
        selecting = false
        report?.let { state.core.cancelZen(it.ticket) }
        report = null
        copy = null
    }

    suspend fun reviewDocument(uri: Uri, resolver: ContentResolver) {
        review(uri) {
            require(uri.scheme == ContentResolver.SCHEME_CONTENT)
            resolver.openInputStream(uri)
        }
    }

    /**
     * The picker can point to slow storage. Keep the browser event queue running during the read.
     */
    suspend fun review(source: Uri? = null, open: () -> InputStream?) {
        if (state.side.locked || showing) return
        state.dismiss()
        state.show(Card.ImportZen)
        val token = ++generation
        var draft: ZenReport? = null
        try {
            withContext(io) {
                val data = requireNotNull(open()).use { readZenBytes(it) }
                try {
                    ensureActive()
                    synchronized(reader) {
                        if (token == generation) draft = state.core.reviewZen(data)
                    }
                } finally {
                    data.fill(0)
                }
            }
            if (token == generation && !state.side.locked) {
                if (!state.separate && draft?.protectedNote != null) document = source
                report = draft
                draft = null
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            if (token == generation) {
                state.dismiss()
                state.message =
                    (e as? LabException)?.message
                        ?: "Couldn’t read this file. Choose a Zen session snapshot."
            }
        } finally {
            draft?.let { state.core.cancelZen(it.ticket) }
        }
    }

    fun select(index: Int) {
        val choices = report ?: return
        if (
            !showing ||
                saving ||
                selecting ||
                index !in choices.sources.indices ||
                state.side.locked
        )
            return
        val token = generation
        selecting = true
        queue {
            var next: ZenReport? = null
            try {
                withContext(io) {
                    synchronized(reader) {
                        if (generation == token)
                            next = state.core.selectZenSource(choices.ticket, index.toUInt())
                    }
                }
                if (token == generation && !state.side.locked) {
                    report = next
                    next = null
                }
            } finally {
                if (token == generation) {
                    selecting = false
                    if (report === choices) state.dismiss()
                }
                next?.let { state.core.cancelZen(it.ticket) }
            }
        }
    }

    fun confirm(current: Set<String>) {
        val review = report ?: return
        if (!review.canImport || saving || !showing) return
        val choices = current.toList()
        saving = true
        queue {
            try {
                val space = withContext(io) { state.core.confirmZen(review.ticket, choices) }
                state.changeSpace(space)
                state.revealing = !state.docked
                state.message = "Import complete. Select a tab to load it."
            } finally {
                saving = false
                state.dismiss()
            }
        }
    }

    fun previous(space: String = "") {
        if (saving || state.side.locked) return
        state.dismiss()
        state.show(Card.BeforeImport)
        val token = ++generation
        queue {
            try {
                val saved = withContext(io) { state.core.beforeImport(space) }
                if (token == generation) {
                    copy = saved
                    if (saved == null)
                        state.message = "There’s no recovery copy on this device yet."
                }
            } finally {
                if (token == generation && copy == null) state.dismiss()
            }
        }
    }

    fun delete() {
        if (saving || copy == null) return
        state.mutate { forgetBeforeImport() }
    }

    fun openCopy(id: String) {
        val item = copy?.item(id) ?: return
        if (!item.folder && webAddress(item.url) != null) {
            state.dismiss()
            state.open(item.url)
        }
    }
}
