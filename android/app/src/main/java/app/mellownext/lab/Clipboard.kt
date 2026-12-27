package app.mellownext.lab

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.PersistableBundle

internal fun Context.clipboard() = requireNotNull(getSystemService(ClipboardManager::class.java))

internal fun Context.copySensitive(raw: String) {
    val clip = ClipData.newPlainText("Mellow Next", raw)
    clip.description.extras =
        PersistableBundle().apply {
            // ClipDescription.EXTRA_IS_SENSITIVE, including on Android 12 and earlier.
            putBoolean("android.content.extra.IS_SENSITIVE", true)
        }
    clipboard().setPrimaryClip(clip)
}
