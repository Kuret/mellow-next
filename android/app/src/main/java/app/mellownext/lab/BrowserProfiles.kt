package app.mellownext.lab

import android.content.Context
import android.net.Uri
import androidx.core.content.edit
import app.mellownext.core.Session
import java.io.File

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

    @Synchronized
    fun open(): Session {
        current?.let {
            return it
        }
        return Session.openBrowser(directory.path, storage).also { current = it }
    }

    @Synchronized
    fun pair(uri: Uri?): Session {
        val session =
            if (uri == null) open().joinTrial()
            else {
                val input = requireNotNull(context.contentResolver.openInputStream(uri))
                val bytes = input.use(::readTestProfile)
                try {
                    open().pairProfile(bytes)
                } finally {
                    bytes.fill(0)
                }
            }
        localOnly = false
        current = session
        return session
    }

    @Synchronized
    fun release(core: Session) {
        if (core !== current) core.close()
    }
}
