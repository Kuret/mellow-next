package app.mellownext.lab

import android.content.Context
import android.net.Uri
import androidx.core.content.edit
import app.mellownext.core.Session
import java.io.File

internal const val FASTER_GECKO = true

/**
 * The browser, the probe activity and each dedicated trial have separate profiles. Reopening an
 * Activity must not start a second SQLite writer.
 */
internal class BrowserProfiles(private val context: Context, private val storage: AndroidStorage) {
    private val directory
        get() = File(context.noBackupFilesDir, "browser")

    val edits = ProfileEdits(this)
    private var current: Session? = null
    private val settings
        get() = context.getSharedPreferences("window", Context.MODE_PRIVATE)

    var localOnly: Boolean
        get() = settings.getBoolean("localOnly", false)
        set(value) {
            settings.edit { putBoolean("localOnly", value) }
        }

    /** For this device only. Each tab keeps the surface that it opened with. */
    var fasterGecko: Boolean
        get() = settings.getBoolean("fasterGecko", FASTER_GECKO)
        set(value) {
            settings.edit { putBoolean("fasterGecko", value) }
        }

    @Synchronized fun currentSession(): Session? = current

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
        edits.locked(core)
        current = next
        localOnly = !next.sidebar().paired
    }

    @Synchronized
    fun release(core: Session) {
        if (core !== current) core.close()
    }
}
