package app.mellownext.lab

import android.content.ContentResolver
import android.content.Context
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.core.content.edit
import app.mellownext.core.Session
import java.io.File
import java.util.UUID

/**
 * The browser, the probe activity and each dedicated trial have separate profiles. Reopening an
 * Activity must not start a second SQLite writer.
 */
internal class BrowserProfiles(private val context: Context, private val storage: AndroidStorage) {
    private val directory
        get() = File(context.noBackupFilesDir, "browser")

    private var current: Session? = null
    private val settings
        get() = context.getSharedPreferences("window", Context.MODE_PRIVATE)

    var localOnly: Boolean
        get() = settings.getBoolean("localOnly", false)
        set(value) {
            settings.edit { putBoolean("localOnly", value) }
        }

    @Synchronized fun currentSession(): Session? = current

    // A provider URI belongs only to the current session. Never send it to the
    // system in an intent or keep a persistable grant. The token can be spent
    // once to open the password prompt in a newly launched Activity.
    private data class ZenRequest(
        val key: String,
        val space: String?,
        val document: Uri,
        val until: Long,
    )

    private var pendingZen: ZenRequest? = null

    @Synchronized
    fun offerZen(root: Session, space: String?, document: Uri): String? {
        if (root !== current || document.scheme != ContentResolver.SCHEME_CONTENT) return null
        val key = UUID.randomUUID().toString()
        pendingZen = ZenRequest(key, space, document, SystemClock.elapsedRealtime() + 30_000)
        Handler(Looper.getMainLooper()).postDelayed({ discardZen(key) }, 30_000)
        return key
    }

    @Synchronized
    private fun discardZen(key: String) {
        if (pendingZen?.key == key) pendingZen = null
    }

    @Synchronized
    fun takeZen(root: Session, space: String?, key: String): Uri? {
        val request = pendingZen ?: return null
        if (key != request.key || root !== current || space != request.space) return null
        pendingZen = null
        return request.document.takeIf { SystemClock.elapsedRealtime() < request.until }
    }

    @Synchronized
    fun open(): Session {
        current?.let {
            return it
        }
        return Session.openBrowser(directory.path, storage).also { current = it }
    }

    fun pair(uri: Uri?): Session {
        return if (uri == null) open().joinTrial()
        else {
            val input = requireNotNull(context.contentResolver.openInputStream(uri))
            val bytes = input.use(::readTestProfile)
            try {
                open().pairProfile(bytes)
            } finally {
                bytes.fill(0)
            }
        }
    }

    // Only the retained window may commit a replacement once its previous
    // profile is ready to close. Never hold the monitor over relay I/O.
    @Synchronized
    fun replace(core: Session, next: Session) {
        check(current === core)
        pendingZen = null
        current = next
        localOnly = !next.sidebar().paired
    }

    @Synchronized
    fun release(core: Session) {
        if (core !== current) core.close()
    }
}
