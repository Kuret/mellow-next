package app.mellownext.lab

import android.webkit.WebView
import androidx.compose.runtime.*
import androidx.compose.ui.unit.IntSize
import androidx.webkit.WebMessageCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import org.json.JSONObject

/** What a compared page tells the pair. Ordinary tabs have none of this. */
internal interface ComparisonEvents {
    /** The script of another document took over, or there is none. */
    fun changed() = Unit

    /** A dialog, file, permission or other request that a comparison doesn't offer. */
    fun refused() = Unit

    fun address(url: String, get: Boolean, sameDocument: Boolean) = Unit

    /** The page at the last address is a plain GET after all. */
    fun proven() = Unit

    fun loading(running: Boolean) = Unit
}

/**
 * One connection per main document. Pages cannot ask native code to send input. The only
 * unsolicited messages we accept are connect and disconnect. Only a bounded answer from the current
 * port for the current query reaches Rust.
 */
internal class ComparisonChannel(private val events: ComparisonEvents) {
    private var port: Any? = null
    private var send: ((String) -> Unit)? = null
    // WebView gives each frame a connection of its own. GeckoView reaches
    // them through the connection of the page.
    private val frames = mutableMapOf<Any, (String) -> Unit>()
    private var expected: Long? = null
    private var answer: ((String) -> Unit)? = null
    // Size checks must never replace a pending click or scroll query.
    // Rust uses unsigned integer IDs. Layout reads use a separate namespace.
    private var nextSize = 0L
    private var sizeRequest: String? = null
    var revision by mutableLongStateOf(0L)
        private set

    var viewport by mutableStateOf<IntSize?>(null)
        private set

    var closed by mutableStateOf(false)
        private set

    var ready by mutableStateOf(false)
        private set

    fun connect(owner: Any, post: (String) -> Unit) {
        if (closed) return
        if (port != null && port !== owner) clear()
        port = owner
        send = post
        ready = true
        events.changed()
    }

    fun join(frame: Any, post: (String) -> Unit) {
        if (!closed && frames.size < MAX_FRAMES) frames[frame] = post
    }

    fun disconnect(owner: Any) {
        frames.remove(owner)
        if (port !== owner) return
        clear()
        if (!closed) events.changed()
    }

    fun layoutChanged() {
        sizeRequest = null
        viewport = null
        revision++
    }

    fun started() {
        layoutChanged()
        if (!closed) events.loading(true)
    }

    fun address(url: String, get: Boolean, sameDocument: Boolean) {
        if (!sameDocument) layoutChanged()
        if (!closed) events.address(url, get, sameDocument)
    }

    fun proven() {
        if (!closed) events.proven()
    }

    fun finished() {
        if (!closed) events.loading(false)
    }

    fun refuse() {
        if (!closed) events.refused()
    }

    fun cancel() {
        expected = null
        answer = null
    }

    private fun clear() {
        layoutChanged()
        cancel()
        ready = false
        port = null
        send = null
        frames.clear()
    }

    fun close() {
        closed = true
        clear()
    }

    fun inspect(json: String, receive: (String) -> Unit): Boolean {
        val dispatch = send ?: return false
        val question = parse(json) ?: return false
        expected = id(question) ?: return false
        answer = receive
        // Only the frame that the question names gives an answer.
        if ((question.optJSONArray("frame")?.length() ?: 0) > 0)
            frames.values.toList().forEach { runCatching { it(json) } }
        return runCatching { dispatch(json) }.onFailure { cancel() }.isSuccess
    }

    fun measure(): Boolean {
        val dispatch = send ?: return false
        val ticket = "viewport/${++nextSize}"
        sizeRequest = ticket
        return runCatching { dispatch("""{"id":"$ticket","purpose":"Viewport"}""") }
            .onFailure { if (sizeRequest == ticket) sizeRequest = null }
            .isSuccess
    }

    fun receive(owner: Any, json: String) {
        if (owner !== port && owner !in frames) return
        val reply = parse(json) ?: return
        val ticket = reply.opt("id")
        if (ticket is String) {
            if (owner !== port || ticket != sizeRequest) return
            val result = reply.optJSONObject("viewport") ?: return
            fun dimension(key: String) = (result.opt(key) as? Int)?.takeIf { it in 1..65535 }
            viewport = IntSize(dimension("width") ?: return, dimension("height") ?: return)
            sizeRequest = null
            return
        }
        val done = answer ?: return
        if (id(reply) != expected) return
        cancel()
        done(json)
    }

    private fun parse(json: String) =
        if (json.length <= MAX_MESSAGE) runCatching { JSONObject(json) }.getOrNull() else null

    private fun id(message: JSONObject): Long? {
        val value = message.opt("id")
        return if (value is Int || value is Long)
            (value as Number).toLong().takeIf { it in 1..4294967295L }
        else null
    }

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
                        (top && origin.scheme !in setOf("https", "http")) ||
                        message.type != WebMessageCompat.TYPE_STRING
                )
                    return@addWebMessageListener
                when (val json = message.data ?: return@addWebMessageListener) {
                    "ready" -> if (top) connect(proxy, proxy::postMessage)
                    "frame" -> if (!top) join(proxy, proxy::postMessage)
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

    private companion object {
        const val MAX_MESSAGE = 4096
        const val MAX_FRAMES = 200
    }
}
