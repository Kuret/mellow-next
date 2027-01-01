package app.mellownext.lab

import android.annotation.SuppressLint
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import app.mellownext.core.MobileVerdict
import app.mellownext.core.sameWebOrigin
import app.mellownext.core.webAddress
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

internal fun WebResourceRequest.header(name: String) =
    requestHeaders?.entries?.firstOrNull { it.key.equals(name, ignoreCase = true) }?.value

/** WebView doesn't say what a request is for. Newer versions send a header that does. */
internal fun WebResourceRequest.kind(): String =
    when (header("Sec-Fetch-Dest")) {
        "script",
        "worker",
        "sharedworker",
        "serviceworker",
        "audioworklet",
        "paintworklet" -> "script"
        "image" -> "image"
        "style" -> "style"
        "font" -> "font"
        "audio",
        "video",
        "track" -> "media"
        "iframe",
        "frame" -> "frame"
        "object",
        "embed" -> "object"
        "empty" -> "fetch"
        else ->
            when (url.lastPathSegment?.substringAfterLast('.', "")?.lowercase()) {
                "js",
                "mjs" -> "script"
                "css" -> "style"
                "jpg",
                "jpeg",
                "png",
                "webp",
                "avif",
                "gif",
                "svg" -> "image"
                "woff",
                "woff2",
                "ttf" -> "font"
                else -> "other"
            }
    }

internal fun blockedResponse() =
    WebResourceResponse(
        "text/plain",
        "utf-8",
        403,
        "Blocked",
        emptyMap(),
        byteArrayOf().inputStream(),
    )

private fun replacement(mime: String, body: ByteArray) =
    WebResourceResponse(
        mime.substringBefore(';').trim(),
        if (mime.startsWith("text/") || "javascript" in mime) "utf-8" else null,
        200,
        "OK",
        // A page may ask for a replaced script or image across origins.
        mapOf("Access-Control-Allow-Origin" to "*", "Cache-Control" to "no-store"),
        body.inputStream(),
    )

/** WebView can't change the address of a request. That verdict lets the request through. */
internal fun MobileVerdict.response(): WebResourceResponse? =
    when (this) {
        is MobileVerdict.Allow,
        is MobileVerdict.Rewrite -> null
        is MobileVerdict.Block,
        is MobileVerdict.Stop -> blockedResponse()
        is MobileVerdict.Replace -> replacement(mime, body)
    }

/**
 * The blocker of one WebView. WebView asks about requests on its own threads, so the address of the
 * document is volatile and the totals have a lock. Only the first address of a redirect chain ever
 * arrives here.
 */
internal class ChromiumFilter(
    private val page: PageFilter,
    private val io: CoroutineDispatcher,
    private val post: (() -> Unit) -> Unit,
    private val stopped: (String) -> Unit = {},
) {
    private class Totals(val top: String) {
        var blocked = 0L
        val rows = LinkedHashMap<Pair<String, String>, Long>()
    }

    @Volatile private var filters: SpaceFilters? = null
    @Volatile private var document = ""
    @Volatile private var pending = ""
    @Volatile private var once: String? = null
    private val totals = ArrayDeque<Totals>()
    private var posted = false
    private var enabled = true

    /** Call this off the main thread. True means the WebView may load a page. */
    suspend fun prepare(): Boolean {
        val open = page.opened() ?: return false
        val space = page.space
        val ready =
            withContext(io) {
                runCatching { open.prepare(space) }.getOrDefault(false)
            }
        filters = open.takeIf { ready && page.now === open }
        return filters != null
    }

    private fun verdict(url: String, source: String, top: String, kind: String, method: String) =
        // No rules, no request. This also covers a Space that locked just now.
        page.now
            ?.takeIf { it === filters }
            ?.let { runCatching { it.check(page.space, url, source, top, kind, method) }.getOrNull() }
            ?: if (kind == "document") MobileVerdict.Stop else MobileVerdict.Block

    /** True if a list says that this page is malicious and the owner hasn't opened it anyway. */
    fun stops(url: String, method: String = "GET"): Boolean {
        val address = webAddress(url)?.url ?: url
        val permitted = once == address
        if (verdict(url, "", url, "document", method) !is MobileVerdict.Stop || permitted)
            return false
        stopped(address)
        return true
    }

    fun permit(url: String) {
        once = webAddress(url)?.url ?: url
    }

    fun intercept(request: WebResourceRequest): WebResourceResponse? {
        val url = request.url.toString()
        if (request.isForMainFrame) {
            if (stops(url, request.method)) return blockedResponse()
            pending = url
            // A reload has the same address, but it is another document.
            synchronized(totals) { totals.removeAll { it.top == url } }
            return null
        }
        val source = request.header("Referer") ?: document.ifEmpty { pending }
        val top = top(source)
        val kind = request.kind()
        val verdict = verdict(url, source, top, kind, request.method)
        val answer = verdict.response() ?: return null
        count(top, request.url.host.orEmpty(), kind)
        return answer
    }

    /**
     * The first requests of a new page can come before WebView reports that page. They name it as
     * their source, while the previous one can still be finishing its own.
     */
    private fun top(source: String): String {
        val next = pending
        if (next.isNotEmpty() && (document.isEmpty() || sameWebOrigin(source, next))) return next
        return document
    }

    private fun count(top: String, host: String, kind: String) {
        synchronized(totals) {
            val current =
                totals.firstOrNull { it.top == top }
                    ?: Totals(top).also {
                        totals.addLast(it)
                        if (totals.size > 2) totals.removeFirst()
                    }
            current.blocked++
            val key = host to kind
            current.rows[key] = (current.rows.remove(key) ?: 0) + 1
            if (current.rows.size > PageBlocking.MAX_ROWS)
                current.rows.remove(current.rows.keys.first())
            if (posted) return
            posted = true
        }
        post(::report)
    }

    /** On the main thread, a few times a second at most. */
    private fun report() {
        val (blocked, rows) =
            synchronized(totals) {
                posted = false
                val current = totals.firstOrNull { it.top == document } ?: return
                current.blocked to
                    current.rows.map { (key, n) -> FilterHit(key.first, key.second, n) }.reversed()
            }
        page.report(enabled, blocked, rows)
    }

    fun started(url: String) {
        document = url
        pending = ""
        once = null
        page.restarted()
        val space = page.space
        enabled = filters?.let { runCatching { it.active(space, url) }.getOrNull() } ?: true
        page.report(enabled, 0, emptyList())
        synchronized(totals) {
            totals.removeAll { it.top != url }
            posted = false
        }
        report()
    }

    /** A History API call gives the same document another address. */
    fun moved(url: String) {
        synchronized(totals) {
            val current = totals.firstOrNull { it.top == document }
            if (current != null && document != url) {
                totals.remove(current)
                totals.addLast(
                    Totals(url).also {
                        it.blocked = current.blocked
                        it.rows.putAll(current.rows)
                    }
                )
            }
            document = url
        }
    }

    /** The script that hides elements in one frame. Empty where there is nothing to hide. */
    fun styles(frame: String): String =
        filters
            ?.let { runCatching { it.document(page.space, frame, document.ifEmpty { frame }) } }
            ?.getOrNull()
            ?.isolatedScript
            .orEmpty()

    fun selectors(frame: String, classes: List<String>, ids: List<String>): List<String> =
        filters
            ?.let { runCatching { it.selectors(page.space, frame, classes, ids) } }
            ?.getOrNull()
            .orEmpty()
}

/**
 * Hides elements from a world of its own, in every frame. The page sends its own address and the
 * class names and ids that it uses. The answer is a style sheet. None of this reaches page scripts.
 */
internal class ChromiumStyles(
    private val filter: ChromiumFilter,
    private val scope: CoroutineScope,
) {
    private var remove: (() -> Unit)? = null

    fun supported() =
        WebViewFeature.isFeatureSupported(WebViewFeature.JS_INJECTION_IN_FRAME_AND_WORLD)

    @SuppressLint("RequiresFeature")
    fun install(view: WebView): Boolean {
        if (!supported()) return false
        val world = WebViewCompat.getExecutionWorld(view, WORLD)
        try {
            WebViewCompat.addWebMessageListener(view, LISTENER, ORIGINS, world) { _, message, _, _, reply ->
                val text = message.data ?: return@addWebMessageListener
                scope.launch {
                    val script = withContext(Dispatchers.IO) { script(text) } ?: return@launch
                    // The frame can go away before its answer.
                    runCatching { reply.executeJavaScript(script) {} }
                }
            }
            val start =
                WebViewCompat.addJavaScriptOnEvent(
                    view,
                    SCRIPT,
                    WebViewCompat.INJECTION_EVENT_DOCUMENT_START,
                    ORIGINS,
                    world,
                )
            remove = {
                runCatching { start.remove() }
                runCatching { WebViewCompat.removeWebMessageListener(view, world, LISTENER) }
            }
            return true
        } catch (_: RuntimeException) {
            runCatching { WebViewCompat.removeWebMessageListener(view, world, LISTENER) }
            return false
        }
    }

    internal fun script(text: String): String? {
        val message = runCatching { JSONObject(text) }.getOrNull() ?: return null
        val frame = message.optString("url").takeIf { webAddress(it) != null } ?: return null
        val classes = message.optJSONArray("classes")
        val ids = message.optJSONArray("ids")
        if (classes == null && ids == null) return filter.styles(frame).ifEmpty { null }
        val found = filter.selectors(frame, classes.strings(), ids.strings())
        if (found.isEmpty()) return null
        val css = found.joinToString("") { "$it{display:none!important}\n" }
        return "mellowHide(${JSONObject.quote(css)})"
    }

    private fun JSONArray?.strings() = buildList {
        for (i in 0 until minOf(this@strings?.length() ?: 0, 2000)) add(this@strings!!.optString(i))
    }

    fun close() {
        remove?.invoke()
        remove = null
    }

    internal companion object {
        const val WORLD = "MellowBlocker"
        const val LISTENER = "mellowBlocker"
        private val ORIGINS = setOf("*")

        const val SCRIPT =
            """(() => {
  "use strict";
  if (!/^https?:$/.test(location.protocol)) return;
  const send = (data) => {
    try {
      mellowBlocker.postMessage(JSON.stringify({ url: location.href, ...data }));
    } catch {}
  };
  globalThis.mellowHide = (css) => {
    const style = document.createElement("style");
    style.textContent = css;
    (document.head || document.documentElement)?.append(style);
  };
  send({});
  const seen = new Set();
  let classes = [], ids = [], timer = 0;
  const note = (list, key, name) => {
    if (!name || name.length > 200 || seen.has(key) || seen.size > 20000) return;
    seen.add(key);
    list.push(name);
  };
  const look = (node) => {
    if (node.nodeType !== 1) return;
    note(ids, "#" + node.id, typeof node.id === "string" ? node.id : "");
    for (const name of node.classList) note(classes, "." + name, name);
  };
  const flush = () => {
    timer = 0;
    while (classes.length || ids.length)
      send({ classes: classes.splice(0, 1000), ids: ids.splice(0, 1000) });
  };
  const later = () => { timer ||= setTimeout(flush, 60); };
  const scan = (root) => {
    look(root);
    for (const node of root.querySelectorAll?.("[class],[id]") || []) look(node);
    if (classes.length || ids.length) later();
  };
  new MutationObserver((changes) => {
    for (const change of changes) {
      if (change.type === "attributes") { look(change.target); if (classes.length || ids.length) later(); }
      else for (const node of change.addedNodes) scan(node);
    }
  }).observe(document, {
    childList: true, subtree: true, attributes: true, attributeFilter: ["class", "id"],
  });
  scan(document);
})();"""
    }
}
