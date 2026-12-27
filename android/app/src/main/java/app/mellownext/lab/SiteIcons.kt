package app.mellownext.lab

import android.graphics.Bitmap
import app.mellownext.core.SiteIcon
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.roundToInt

internal class SitePixels(val width: Int, val height: Int, val bgra: ByteArray) {
    fun bitmap(): Bitmap? {
        if (width !in 1..64 || height !in 1..64 || bgra.size != width * height * 4) return null
        // Android's public pixel API uses straight ARGB ints. Their little
        // endian representation is the same BGRA used by the desktop cache.
        val pixels = IntArray(width * height)
        ByteBuffer.wrap(bgra).order(ByteOrder.LITTLE_ENDIAN).asIntBuffer().get(pixels)
        return Bitmap.createBitmap(pixels, width, height, Bitmap.Config.ARGB_8888)
    }

    companion object {
        fun from(icon: Bitmap): SitePixels? {
            if (icon.isRecycled || icon.width !in 1..512 || icon.height !in 1..512) return null
            return runCatching {
                val software =
                    if (icon.config == Bitmap.Config.HARDWARE)
                        icon.copy(Bitmap.Config.ARGB_8888, false) ?: return null
                    else icon
                val ratio = (48f / maxOf(software.width, software.height)).coerceAtMost(1f)
                val width = (software.width * ratio).roundToInt().coerceAtLeast(1)
                val height = (software.height * ratio).roundToInt().coerceAtLeast(1)
                val scaled = Bitmap.createScaledBitmap(software, width, height, true)
                val pixels = IntArray(width * height)
                scaled.getPixels(pixels, 0, width, 0, 0, width, height)
                val bytes = ByteArray(width * height * 4)
                ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN).asIntBuffer().put(pixels)
                SitePixels(width, height, bytes)
            }
                .getOrNull()
        }
    }
}

internal data class SavedIcon(val revision: String, val bitmap: Bitmap)

internal fun SiteIcon.restore(): SavedIcon? =
    SitePixels(width.toInt(), height.toInt(), bgra).bitmap()?.let { SavedIcon(navigationId, it) }
