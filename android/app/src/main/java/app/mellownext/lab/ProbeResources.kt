package app.mellownext.lab

import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.Proxy
import java.net.URI

internal data class ProbeResponse(
    val status: Int,
    val type: String = "text/plain",
    val content: ByteArray = byteArrayOf(),
    val headers: Map<String, String> = emptyMap(),
)

// WebView calls shouldInterceptRequest only on the first URL in a redirect
// chain. This small transport is exclusive to the disposable test origin. It
// never accepts page navigation, request bodies, cookies or external hosts.
internal class ProbeResources(page: String) {
    private val origin = URI(page)

    init {
        require(
            origin.scheme == "http" &&
                origin.host == "127.0.0.1" &&
                origin.port in 1..65535 &&
                origin.userInfo == null
        )
    }

    fun get(raw: String): ProbeResponse =
        try {
            load(URI(raw), 0)
        } catch (_: Exception) {
            ProbeResponse(502)
        }

    private fun load(url: URI, depth: Int): ProbeResponse {
        if (
            depth > 4 ||
                url.scheme != origin.scheme ||
                url.rawAuthority != origin.rawAuthority ||
                url.rawQuery != null ||
                url.rawFragment != null ||
                url.rawPath != url.path ||
                url.normalize().path != url.path ||
                url.path.startsWith("/ads/")
        )
            return ProbeResponse(403)
        val http = url.toURL().openConnection(Proxy.NO_PROXY) as HttpURLConnection
        val next =
            try {
                http.instanceFollowRedirects = false
                http.useCaches = false
                http.connectTimeout = 2000
                http.readTimeout = 2000
                val status = http.responseCode
                if (status in setOf(301, 302, 303, 307, 308)) {
                    url.resolve(http.getHeaderField("Location") ?: return ProbeResponse(502))
                } else {
                    if (status !in 200..299) return ProbeResponse(if (status == 404) 404 else 502)
                    val type = http.contentType?.substringBefore(';') ?: "text/plain"
                    val headers = mutableMapOf("Cache-Control" to "no-store")
                    http.getHeaderField("Content-Security-Policy")?.let {
                        headers["Content-Security-Policy"] = it
                    }
                    val bytes = ByteArrayOutputStream()
                    if (status != 204)
                        http.inputStream.use { source ->
                            val chunk = ByteArray(4096)
                            while (true) {
                                val count = source.read(chunk)
                                if (count < 0) break
                                if (count == 0 || bytes.size() + count > 65536)
                                    return ProbeResponse(502)
                                bytes.write(chunk, 0, count)
                            }
                        }
                    return ProbeResponse(status, type, bytes.toByteArray(), headers)
                }
            } finally {
                http.disconnect()
            }
        return load(next, depth + 1)
    }
}
