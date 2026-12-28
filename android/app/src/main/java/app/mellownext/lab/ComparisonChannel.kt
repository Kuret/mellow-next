package app.mellownext.lab

import android.webkit.WebView
import androidx.compose.runtime.*
import androidx.webkit.WebMessageCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import app.mellownext.core.ComparisonPause
import org.json.JSONObject

/**
 * One connection per main document. Pages cannot ask native code to send input. The only
 * unsolicited messages we accept are connect and disconnect. Only a bounded answer from the current
 * port for the current query reaches Rust.
 */
internal class ComparisonChannel(
    private val navigation: () -> Unit,
    private val stop: (ComparisonPause) -> Unit,
) {
    private var port: Any? = null
    private var send: ((String) -> Unit)? = null
    private var expected: Long? = null
    private var answer: ((String) -> Unit)? = null
    private var closed = false
    var ready by mutableStateOf(false)
        private set

    fun connect(owner: Any, post: (String) -> Unit) {
        if (closed) return
        if (port != null && port !== owner) disconnect(port!!)
        port = owner
        send = post
        ready = true
    }

    fun disconnect(owner: Any) {
        if (port !== owner) return
        clear()
        changed()
    }

    fun changed() {
        cancel()
        if (!closed) navigation()
    }

    fun block(reason: ComparisonPause = ComparisonPause.PROMPT) {
        if (!closed) stop(reason)
    }

    fun cancel() {
        expected = null
        answer = null
    }

    private fun clear() {
        cancel()
        ready = false
        port = null
        send = null
    }

    fun close() {
        closed = true
        clear()
    }

    fun inspect(json: String, receive: (String) -> Unit): Boolean {
        val dispatch = send ?: return false
        if (json.length > 1024) return false
        expected = id(json) ?: return false
        answer = receive
        return runCatching { dispatch(json) }.onFailure { cancel() }.isSuccess
    }

    fun receive(owner: Any, json: String) {
        if (owner !== port || json.length > 1024) return
        val done = answer ?: return
        if (id(json) != expected) return
        cancel()
        done(json)
    }

    private fun id(json: String): Long? = runCatching {
        JSONObject(json).getLong("id")
    }
        .getOrNull()
        ?.takeIf { it in 1..4294967295L }

    fun install(view: WebView) {
        if (WebViewFeature.isFeatureSupported(WebViewFeature.JS_INJECTION_IN_FRAME_AND_WORLD)) {
            val world = WebViewCompat.getExecutionWorld(view, "MellowComparison")
            val origins = setOf("*")
            WebViewCompat.addWebMessageListener(view, "mellowChecks", origins, world) {
                source,
                message,
                origin,
                top,
                proxy ->
                if (
                    source !== view ||
                        !top ||
                        origin.scheme !in setOf("https", "http") ||
                        message.type != WebMessageCompat.TYPE_STRING
                )
                    return@addWebMessageListener
                when (val json = message.data ?: return@addWebMessageListener) {
                    "ready" -> connect(proxy, proxy::postMessage)
                    "gone" -> disconnect(proxy)
                    else -> receive(proxy, json)
                }
            }
            fun asset(file: String) =
                view.context.assets.open("navigation/$file.js").bufferedReader().use {
                    it.readText()
                }
            WebViewCompat.addJavaScriptOnEvent(
                view,
                asset("target") + "\n" + asset("webview"),
                WebViewCompat.INJECTION_EVENT_DOCUMENT_START,
                origins,
                world,
            )
        } else throw UnsupportedOperationException()
    }
}
