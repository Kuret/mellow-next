package app.mellownext.lab

import java.io.File
import java.io.InputStream
import java.io.OutputStream
import java.net.URL
import java.security.MessageDigest
import javax.net.ssl.HttpsURLConnection

internal const val UBO = "uBlock0@raymondhill.net"
internal const val UBO_VERSION = "1.78.2"
internal const val UBO_DIGEST = "8e2ab7a53250b3543318fe5bf98c5017333296b5d24d6070add67142818d10fe"
internal const val SIGNED_PACKAGE =
    "https://addons.mozilla.org/firefox/downloads/file/5456990/ublock_origin-1.78.2.xpi"

// Use the current-tab target from the signed extension's own popup.
internal const val UBO_LOGGER = "logger-ui.html#_"

internal fun loggerUrl(extensionBase: String?): String? {
    val root = extensionBase?.removeSuffix("/") ?: return null
    if (!root.matches(Regex("moz-extension://[a-zA-Z0-9-]+"))) return null
    return "$root/$UBO_LOGGER"
}

internal fun checkedCopy(
    input: InputStream,
    output: OutputStream,
    expected: String,
    limit: Int = 12 * 1024 * 1024,
) {
    val hash = MessageDigest.getInstance("SHA-256")
    var written = 0
    val buffer = ByteArray(32 * 1024)
    while (true) {
        val n = input.read(buffer)
        if (n < 0) break
        require(n > 0 && n <= limit - written)
        hash.update(buffer, 0, n)
        output.write(buffer, 0, n)
        written += n
    }
    val actual = hash.digest().joinToString("") { "%02x".format(it) }
    require(written > 0 && actual == expected)
}

// Run after the install prompt. Keep the original AMO signature intact for
// Gecko's own verification. No cookies or browser state enter this request.
internal fun downloadBlocker(cache: File): File {
    val file = File.createTempFile("mellow-blocker-", ".xpi", cache)
    try {
        val link = URL(SIGNED_PACKAGE).openConnection() as HttpsURLConnection
        try {
            link.connectTimeout = 10000
            link.readTimeout = 30000
            link.useCaches = false
            require(link.responseCode == 200 && link.url.protocol == "https")
            link.inputStream.use { input ->
                file.outputStream().use { output -> checkedCopy(input, output, UBO_DIGEST) }
            }
        } finally {
            link.disconnect()
        }
        return file
    } catch (e: Exception) {
        file.delete()
        throw e
    }
}
