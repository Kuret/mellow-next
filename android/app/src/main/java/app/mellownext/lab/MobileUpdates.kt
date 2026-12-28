package app.mellownext.lab

import android.content.Context
import android.net.Uri
import androidx.compose.runtime.*
import app.mellownext.release.*
import java.io.File
import java.nio.file.Files
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex

internal enum class UpdateStep {
    Idle,
    Checking,
    Current,
    Available,
    Downloading,
    Verifying,
    Ready,
    Choosing,
    Saving,
    Saved,
    CheckFailed,
    DownloadFailed,
    InvalidPackage,
    SaveFailed,
    Cancelling,
}

private fun releaseClient(context: Context): AndroidUpdate {
    check(BuildConfig.RELEASE_UPDATES)
    check(androidChannel()?.installed == BuildConfig.VERSION_CODE)
    return AndroidUpdate(File(context.noBackupFilesDir, "android-updates").absolutePath)
}

// One owner per sheet. Selection, transfer and export all belong to the same
// approved tuple. No links, pages or sync messages can start an update.
internal class MobileUpdates(
    private val context: Context,
    private val scope: CoroutineScope,
    val installed: Int = BuildConfig.VERSION_CODE,
    private val client: () -> AndroidUpdateInterface = { releaseClient(context) },
    private val verify: (ReleaseApk, File) -> Unit = { apk, file ->
        apk.verify(context, installed, file)
    },
    private val save: suspend (ReleaseApk, File, Uri) -> Unit = { apk, file, uri ->
        writeNewDocument(context, uri) { apk.export(file, it) }
    },
    private val io: CoroutineDispatcher = Dispatchers.IO,
) : AutoCloseable {
    var step by mutableStateOf(UpdateStep.Idle)
        private set

    var offer by mutableStateOf<ReleaseApk?>(null)
        private set

    private var running: Job? = null
    private var picker: CompletableDeferred<Uri>? = null
    private var closed = false
    private val guard = Any()
    private var connection: AndroidUpdateInterface? = null

    fun percent(): Int = synchronized(guard) { connection?.percent()?.toInt() ?: 0 }

    private suspend fun <T> request(block: (AndroidUpdateInterface) -> T): T =
        withContext(io) {
            val link = client()
            try {
                synchronized(guard) { connection = link }
                // Cancellation can race with opening the library for the first time.
                currentCoroutineContext().ensureActive()
                block(link)
            } finally {
                synchronized(guard) { connection = null }
                (link as? AutoCloseable)?.close()
            }
        }

    private fun start(first: UpdateStep, block: suspend () -> Unit) {
        if (closed || running != null) return
        step = first
        val task =
            scope.launch(start = CoroutineStart.UNDISPATCHED) {
                try {
                    block()
                } catch (_: CancellationException) {
                    step = UpdateStep.Idle
                } catch (_: LinkageError) {
                    failed()
                } catch (_: Exception) {
                    failed()
                } finally {
                    running = null
                    picker = null
                }
            }
        running = task.takeUnless { it.isCompleted }
    }

    private fun failed() {
        step =
            when (step) {
                UpdateStep.Checking -> UpdateStep.CheckFailed
                UpdateStep.Verifying -> UpdateStep.InvalidPackage
                UpdateStep.Saving -> UpdateStep.SaveFailed
                UpdateStep.Cancelling -> UpdateStep.Idle
                else -> UpdateStep.DownloadFailed
            }
    }

    fun checkNow() {
        start(UpdateStep.Checking) {
            offer = null
            val signed = request { it.check() }
            offer = signed?.let {
                require(it.build > installed)
                ReleaseApk(it.build, it.bytes, it.sha256)
            }
            step = if (offer == null) UpdateStep.Current else UpdateStep.Available
        }
    }

    fun download() {
        val approved = offer ?: return
        if (step != UpdateStep.Available) return
        start(UpdateStep.Downloading) {
            // Reserve the scratch directory until the picker has finished. An
            // earlier process may have been killed with a partial APK here.
            check(downloadLock.tryLock())
            var staging: File? = null
            try {
                val file = request {
                    val cache = File(context.cacheDir, "release-downloads")
                    check(cache.mkdirs() || cache.isDirectory)
                    cache
                        .listFiles()
                        ?.filter { it.name.startsWith("pending-") }
                        ?.forEach { old -> old.deleteRecursively() }
                    val dir = Files.createTempDirectory(cache.toPath(), "pending-").toFile()
                    staging = dir
                    val target = AndroidPackage(approved.build, approved.bytes, approved.sha256)
                    val apk = File(it.stage(target, dir.absolutePath))
                    require(
                        apk.canonicalFile.parentFile == dir.canonicalFile &&
                            apk.isFile &&
                            !Files.isSymbolicLink(apk.toPath())
                    )
                    apk
                }
                step = UpdateStep.Verifying
                withContext(io) { verify(approved, file) }
                val destination = CompletableDeferred<Uri>()
                picker = destination
                step = UpdateStep.Ready
                val uri = destination.await()
                withContext(io) { save(approved, file, uri) }
            } finally {
                try {
                    withContext(NonCancellable + io) { staging?.deleteRecursively() }
                } finally {
                    downloadLock.unlock()
                }
            }
            step = UpdateStep.Saved
        }
    }

    fun choose(): String? {
        if (step != UpdateStep.Ready || closed) return null
        step = UpdateStep.Choosing
        return requireNotNull(offer).filename
    }

    fun chosen(uri: Uri?) {
        if (step != UpdateStep.Choosing || closed) return
        if (uri == null) step = UpdateStep.Ready
        else {
            step = UpdateStep.Saving
            picker?.complete(uri)
        }
    }

    fun cancel() {
        val task = running ?: return
        step = UpdateStep.Cancelling
        task.cancel()
        synchronized(guard) { connection?.cancel() }
    }

    override fun close() {
        closed = true
        cancel()
    }

    private companion object {
        val downloadLock = Mutex()
    }
}
