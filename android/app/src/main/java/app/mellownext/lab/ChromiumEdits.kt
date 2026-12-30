package app.mellownext.lab

import android.webkit.WebView
import androidx.webkit.WebMessageCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature

/**
 * Observes trusted DOM input and change events from an isolated execution world for ordinary
 * Chromium tabs, covering form controls and toolbar paste that bypass Android's InputConnection.
 * Signals are edit-only booleans with no field, URL, navigation, or permission data.
 */
internal class ChromiumEdits(
    private val page: MobileTab,
    private val live: (Any) -> Boolean,
    private val bridge: Bridge = WebViewBridge,
) {
    internal interface Bridge {
        fun supported(): Boolean

        fun install(
            target: Any,
            world: String,
            listener: String,
            script: String,
            onMessage: (Any, String?, String?) -> Unit,
        ): Registration
    }

    internal interface Registration {
        fun close()
    }

    private var registration: Registration? = null
    private var attached: Any? = null
    private var closed = false

    fun install(view: WebView): Boolean = installTarget(view)

    internal fun installTarget(target: Any): Boolean {
        if (closed || registration != null || !eligible(page) || !bridge.supported()) return false
        val handle =
            try {
                bridge.install(target, WORLD, LISTENER, SCRIPT) { source, scheme, payload ->
                    receive(source, scheme, payload)
                }
            } catch (_: UnsupportedOperationException) {
                // Older providers can keep using the native keyboard hooks.
                return false
            }
        if (closed) {
            runCatching { handle.close() }
            return false
        }
        attached = target
        registration = handle
        return true
    }

    internal fun receive(source: Any, scheme: String?, payload: String?): Boolean {
        if (
            closed ||
                source !== attached ||
                !live(source) ||
                !eligible(page) ||
                scheme !in WEB_SCHEMES ||
                payload != SIGNAL
        )
            return false
        page.userInput()
        return true
    }

    fun close() {
        if (closed) return
        closed = true
        val handle = registration
        registration = null
        attached = null
        runCatching { handle?.close() }
    }

    internal companion object {
        const val WORLD = "MellowEdits"
        const val LISTENER = "mellowEdits"
        const val SIGNAL = "1"
        private val WEB_SCHEMES = setOf("https", "http")
        private val ORIGINS = setOf("*")

        fun eligible(page: MobileTab): Boolean =
            page.privateContext == null &&
                page.partition == null &&
                page.comparison == null &&
                page.sites?.testing == false

        // Runs in a per-WebView isolated execution world. Emits only a constant signal on trusted
        // input/change events and keeps listening across BFCache restores without reconfiguration.
        const val SCRIPT = """(() => {
  "use strict";
  let edited = false;
  let reported = false;
  const report = () => {
    try {
      mellowEdits.postMessage("1");
    } catch {}
  };
  const mark = (event) => {
    if (!event || !event.isTrusted) return;
    edited = true;
    if (reported) return;
    reported = true;
    report();
  };
  window.addEventListener("input", mark, true);
  window.addEventListener("change", mark, true);
  window.addEventListener(
    "pagehide",
    (event) => {
      if (event && event.isTrusted) reported = false;
    },
    true,
  );
  window.addEventListener(
    "pageshow",
    (event) => {
      if (!event || !event.isTrusted || !event.persisted) return;
      reported = false;
      if (edited) report();
    },
    true,
  );
})();"""

        private object WebViewBridge : Bridge {
            override fun supported(): Boolean =
                WebViewFeature.isFeatureSupported(WebViewFeature.JS_INJECTION_IN_FRAME_AND_WORLD)

            override fun install(
                target: Any,
                world: String,
                listener: String,
                script: String,
                onMessage: (Any, String?, String?) -> Unit,
            ): Registration {
                val view = target as WebView
                val executionWorld = WebViewCompat.getExecutionWorld(view, world)
                WebViewCompat.addWebMessageListener(view, listener, ORIGINS, executionWorld) {
                    source,
                    message,
                    origin,
                    _,
                    _ ->
                    val payload =
                        if (message.type == WebMessageCompat.TYPE_STRING) message.data else null
                    onMessage(source, origin.scheme, payload)
                }
                val handler =
                    try {
                        WebViewCompat.addJavaScriptOnEvent(
                            view,
                            script,
                            WebViewCompat.INJECTION_EVENT_DOCUMENT_START,
                            ORIGINS,
                            executionWorld,
                        )
                    } catch (e: RuntimeException) {
                        runCatching {
                            WebViewCompat.removeWebMessageListener(view, executionWorld, listener)
                        }
                        throw e
                    }
                return object : Registration {
                    override fun close() {
                        runCatching { handler.remove() }
                        runCatching {
                            WebViewCompat.removeWebMessageListener(view, executionWorld, listener)
                        }
                    }
                }
            }
        }
    }
}
