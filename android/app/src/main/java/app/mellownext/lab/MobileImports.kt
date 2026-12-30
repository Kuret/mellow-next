package app.mellownext.lab

import android.app.Activity
import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.DocumentsContract
import androidx.activity.result.contract.ActivityResultContract
import androidx.compose.runtime.*
import app.mellownext.core.*
import java.io.InputStream
import kotlinx.coroutines.*

internal const val ZEN_MAX_FILES = 2
internal const val ZEN_TOO_MANY_MESSAGE = "Choose the Zen snapshot alone or with one session file."
internal const val ZEN_SINGLE_FILE_MESSAGE = "Choose one session file."
internal const val ZEN_MISMATCH_MESSAGE =
    "Choose one Zen snapshot and one session file from the same profile."
internal const val ZEN_READ_FALLBACK = "Couldn’t read this file. Choose a Zen session snapshot."
internal const val ZEN_PAIR_READ_FALLBACK =
    "Couldn’t read one of these files. Choose the Zen snapshot and its session file again."
internal const val ZEN_OPEN_TABS_READ_FALLBACK =
    "Couldn’t read this file. Choose a copy of sessionstore.jsonlz4 from the same Zen profile."

internal fun validZenUri(uri: Uri): Boolean =
    uri.scheme == ContentResolver.SCHEME_CONTENT &&
        !uri.authority.isNullOrBlank() &&
        uri.userInfo == null &&
        uri.fragment == null &&
        !DocumentsContract.isTreeUri(uri)

internal fun validateZenUris(uris: List<Uri>, maxFiles: Int = ZEN_MAX_FILES): String? {
    if (uris.isEmpty()) return if (maxFiles == 1) ZEN_OPEN_TABS_READ_FALLBACK else ZEN_READ_FALLBACK
    if (uris.size > maxFiles) {
        return if (maxFiles == 1) ZEN_SINGLE_FILE_MESSAGE else ZEN_TOO_MANY_MESSAGE
    }
    if (uris.any { !validZenUri(it) }) {
        return if (maxFiles == 1) ZEN_OPEN_TABS_READ_FALLBACK else ZEN_READ_FALLBACK
    }
    if (uris.size == 2 && uris[0] == uris[1]) return ZEN_MISMATCH_MESSAGE
    return null
}

internal sealed interface ZenPick {
    data class Selected(val uris: List<Uri>) : ZenPick

    data class Rejected(val message: String) : ZenPick
}

internal fun parseZenPick(intent: Intent, maxFiles: Int = ZEN_MAX_FILES): ZenPick {
    val clips = intent.clipData
    val uris =
        if (clips != null) {
            if (clips.itemCount == 0) {
                return ZenPick.Rejected(
                    if (maxFiles == 1) ZEN_OPEN_TABS_READ_FALLBACK else ZEN_READ_FALLBACK
                )
            }
            if (clips.itemCount > maxFiles) {
                return ZenPick.Rejected(
                    if (maxFiles == 1) ZEN_SINGLE_FILE_MESSAGE else ZEN_TOO_MANY_MESSAGE
                )
            }
            buildList(clips.itemCount) {
                for (i in 0 until clips.itemCount) {
                    val item = clips.getItemAt(i)
                    val uri = item.uri
                    if (item.intent != null || uri == null) {
                        return ZenPick.Rejected(
                            if (maxFiles == 1) ZEN_OPEN_TABS_READ_FALLBACK else ZEN_READ_FALLBACK
                        )
                    }
                    add(uri)
                }
            }
        } else {
            val data =
                intent.data
                    ?: return ZenPick.Rejected(
                        if (maxFiles == 1) ZEN_OPEN_TABS_READ_FALLBACK else ZEN_READ_FALLBACK
                    )
            listOf(data)
        }
    validateZenUris(uris, maxFiles)?.let {
        return ZenPick.Rejected(it)
    }
    return ZenPick.Selected(uris)
}

internal class PickZenDocuments(private val maxFiles: Int = ZEN_MAX_FILES) :
    ActivityResultContract<Unit, ZenPick?>() {
    init {
        require(maxFiles in 1..ZEN_MAX_FILES)
    }

    override fun createIntent(context: Context, input: Unit): Intent =
        Intent(Intent.ACTION_OPEN_DOCUMENT)
            .addCategory(Intent.CATEGORY_OPENABLE)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            .setType("*/*")
            .apply { if (maxFiles > 1) putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true) }

    override fun parseResult(resultCode: Int, intent: Intent?): ZenPick? {
        if (resultCode != Activity.RESULT_OK || intent == null) return null
        return parseZenPick(intent, maxFiles)
    }
}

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

    var adding by mutableStateOf(false)
        private set

    @Volatile private var generation = 0L
    private val reader = Any()
    val showing
        get() = state.sheet?.card == Card.ImportZen || state.sheet?.card == Card.BeforeImport

    private var documents by mutableStateOf<List<Uri>>(emptyList())
    private var reviewedFiles by mutableIntStateOf(0)

    val canProtect
        get() =
            documents.isNotEmpty() &&
                !state.separate &&
                !saving &&
                !selecting &&
                !adding &&
                report?.protectedNote != null

    val canAddOpenTabs
        get() = documents.size == 1 && mayExtend

    private val mayExtend
        get() =
            state.sheet?.card == Card.ImportZen &&
                !state.protectedSpace &&
                !state.side.locked &&
                !saving &&
                !selecting &&
                !adding &&
                report != null &&
                reviewedFiles == 1 &&
                report?.openTabs == null

    fun takeForProtected(): List<Uri>? {
        if (!canProtect || !showing || state.side.locked) return null
        val uris = documents
        state.dismiss()
        return uris
    }

    fun clear() {
        documents = emptyList()
        reviewedFiles = 0
        generation++
        selecting = false
        adding = false
        report?.let { state.core.cancelZen(it.ticket) }
        report = null
        copy = null
    }

    suspend fun reviewDocuments(uris: List<Uri>, resolver: ContentResolver) {
        if (state.side.locked || showing) return
        validateZenUris(uris)?.let {
            state.message = it
            return
        }
        val files = uris.toList()
        reviewStreams(files, files.map { uri -> { resolver.openInputStream(uri) } })
    }

    suspend fun addOpenTabsDocument(uri: Uri, resolver: ContentResolver) {
        if (!canAddOpenTabs) return
        val files = documents + uri
        val problem = validateZenUris(listOf(uri), maxFiles = 1) ?: validateZenUris(files)
        if (problem != null) {
            state.message = problem
            return
        }
        reviewStreams(
            files,
            files.map { file -> { resolver.openInputStream(file) } },
            extend = true,
        )
    }

    /** Keep the browser responsive while either document provider is reading. */
    suspend fun reviewStreams(
        sources: List<Uri>,
        open: List<() -> InputStream?>,
        extend: Boolean = false,
    ) {
        require(open.size in 1..ZEN_MAX_FILES && (!extend || open.size == 2))
        if (state.side.locked) return
        val previous =
            if (extend) {
                if (!mayExtend) return
                adding = true
                report
            } else {
                if (showing) return
                state.dismiss()
                state.show(Card.ImportZen)
                null
            }
        val replacing = previous?.takeIf { it.canImport || it.sources.isNotEmpty() }?.ticket
        val token = ++generation
        var draft: ZenReport? = null
        try {
            withContext(io) {
                val buffers = mutableListOf<ByteArray>()
                try {
                    for (stream in open) {
                        ensureActive()
                        if (token != generation) return@withContext
                        buffers += requireNotNull(stream()).use { readZenBytes(it) }
                    }
                    ensureActive()
                    synchronized(reader) {
                        if (token == generation) {
                            draft =
                                if (buffers.size == 1) state.core.reviewZen(buffers.single())
                                else state.core.reviewZenPair(buffers[0], buffers[1], replacing)
                        }
                    }
                } finally {
                    buffers.forEach { it.fill(0) }
                }
            }
            if (token == generation && !state.side.locked && report === previous) {
                reviewedFiles = open.size
                documents = if (state.protectedSpace) emptyList() else sources
                report = draft
                draft = null
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            if (token != generation || report !== previous) return
            // A bad second file leaves the original ticket and all radio choices intact.
            if (
                !extend ||
                    e is LabException.Locked ||
                    e is LabException.ZenChanged ||
                    state.side.locked
            ) {
                state.dismiss()
            }
            if (!state.side.locked) {
                state.message =
                    (e as? LabException)?.message
                        ?: when {
                            extend -> ZEN_OPEN_TABS_READ_FALLBACK
                            open.size == 2 -> ZEN_PAIR_READ_FALLBACK
                            else -> ZEN_READ_FALLBACK
                        }
            }
        } finally {
            if (token == generation) adding = false
            draft?.let { state.core.cancelZen(it.ticket) }
        }
    }

    fun select(index: Int) {
        val choices = report ?: return
        if (
            !showing ||
                saving ||
                selecting ||
                adding ||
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
        if (!review.canImport || saving || selecting || adding || !showing || state.side.locked)
            return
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
