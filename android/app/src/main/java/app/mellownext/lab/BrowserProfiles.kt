package app.mellownext.lab

import android.content.ContentResolver
import android.content.Context
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.core.content.edit
import app.mellownext.core.Address
import app.mellownext.core.Session
import app.mellownext.core.webAddress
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

    // The intent can carry a one-use key, never the incoming URL or a
    // document URI. Bind each handoff to the profile, purpose and Space.
    private class Review<T>(val key: String, val space: String?, val value: T, val until: Long)

    private inner class Pending<T> {
        private var offer: Review<T>? = null

        fun put(space: String?, value: T): String {
            val key = UUID.randomUUID().toString()
            offer = Review(key, space, value, SystemClock.elapsedRealtime() + 30_000)
            Handler(Looper.getMainLooper())
                .postDelayed(
                    {
                        synchronized(this@BrowserProfiles) {
                            if (offer?.key == key) clear()
                        }
                    },
                    30_000,
                )
            return key
        }

        fun take(root: Session, space: String?, key: String): T? {
            val request = offer ?: return null
            if (key != request.key || root !== current || space != request.space) return null
            clear()
            return request.value.takeIf { SystemClock.elapsedRealtime() < request.until }
        }

        fun clear() {
            offer = null
        }
    }

    private val pendingZen = Pending<Uri>()
    private val pendingLink = Pending<Address>()
    private val pendingTitle = Pending<String>()

    @Synchronized
    fun offerTitle(root: Session, title: String): String? =
        if (root === current) pendingTitle.put(null, title) else null

    @Synchronized
    fun takeTitle(root: Session, key: String): String? = pendingTitle.take(root, null, key)

    @Synchronized
    fun offerZen(root: Session, space: String?, document: Uri): String? {
        if (root !== current || document.scheme != ContentResolver.SCHEME_CONTENT) return null
        return pendingZen.put(space, document)
    }

    @Synchronized
    fun takeZen(root: Session, space: String?, key: String): Uri? =
        pendingZen.take(root, space, key)

    @Synchronized
    fun offerKeep(root: Session, space: String, link: Address): String? {
        if (root !== current || root.protectedSpaces().none { it.id == space }) return null
        val address = webAddress(link.url)?.takeIf { it == link } ?: return null
        return pendingLink.put(space, address)
    }

    @Synchronized
    fun takeKeep(root: Session, space: String, key: String): Address? =
        pendingLink.take(root, space, key)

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
        pendingZen.clear()
        pendingLink.clear()
        pendingTitle.clear()
        current = next
        localOnly = !next.sidebar().paired
    }

    @Synchronized
    fun release(core: Session) {
        if (core !== current) core.close()
    }
}
