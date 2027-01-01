package app.mellownext.lab

import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import org.json.JSONObject
import org.mozilla.geckoview.*

private const val BLOCKER = "blocker@mellownext.app"
private const val BLOCKER_ASSETS = "resource://android/assets/blocker/"
private const val BLOCKER_PORT = "mellow_blocker"

private suspend fun <T> GeckoResult<T>.await(): T? = suspendCancellableCoroutine { done ->
    accept(
        { if (done.isActive) done.resume(it) },
        { if (done.isActive) done.resumeWithException(it ?: IllegalStateException()) },
    )
}

/**
 * The one GeckoRuntime and the two built-in extensions that it runs. A page asks for a guard after
 * it opened its session, and loads nothing before that guard agrees.
 */
internal class Blocker(
    val runtime: GeckoRuntime,
    private val scope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate),
) : WebExtensionController.ExtensionProcessDelegate {
    private val controller = runtime.webExtensionController
    val navigation by lazy {
        controller.ensureBuiltIn(
            "resource://android/assets/navigation/",
            "navigation@mellownext.app",
        )
    }

    val port = FilterPort(scope)
    private val phase = MutableStateFlow(GeckoProtection.Checking)
    private var spawning = true

    private val addons =
        object : GeckoAddons {
            private suspend fun find(id: String) =
                controller.list().await().orEmpty().firstOrNull { it.id == id }

            override suspend fun runs(id: String) = find(id)?.metaData?.enabled == true

            override suspend fun remove(id: String) {
                find(id)?.let { controller.uninstall(it).await() }
            }

            override suspend fun disable(id: String) {
                find(id)?.let {
                    controller.disable(it, WebExtensionController.EnableSource.APP).await()
                }
            }

            override suspend fun start() {
                val extension = controller.ensureBuiltIn(BLOCKER_ASSETS, BLOCKER).await()
                // Gecko holds messages of the extension until somebody listens.
                checkNotNull(extension).setMessageDelegate(Messages(), BLOCKER_PORT)
            }
        }

    init {
        controller.setExtensionProcessDelegate(this)
        start()
    }

    internal fun start() {
        phase.value = GeckoProtection.Checking
        scope.launch {
            val started =
                try {
                    startBlocker(addons)
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    false
                }
            phase.value = if (started) GeckoProtection.Ready else GeckoProtection.Unavailable
        }
    }

    private fun recover(action: PortRecovery) {
        when (action) {
            PortRecovery.Wake -> controller.enableExtensionProcessSpawning()
            // ensureBuiltIn would keep a stalled copy of the same version.
            PortRecovery.Reload ->
                controller.installBuiltIn(BLOCKER_ASSETS).accept(
                    { it?.setMessageDelegate(Messages(), BLOCKER_PORT) },
                    { /* Without a new connection the page stays blocked. */ },
                )
        }
    }

    private inner class Messages : WebExtension.MessageDelegate {
        override fun onConnect(connection: WebExtension.Port) {
            val sender = connection.sender
            if (
                connection.name != BLOCKER_PORT ||
                    sender.webExtension.id != BLOCKER ||
                    sender.environmentType != WebExtension.MessageSender.ENV_TYPE_EXTENSION
            ) {
                connection.disconnect()
                return
            }
            val link =
                object : FilterLink {
                    override fun send(message: JSONObject) {
                        connection.postMessage(message)
                    }

                    override fun close() = connection.disconnect()
                }
            // The delegate may immediately receive a queued hello.
            port.connect(link)
            connection.setDelegate(
                object : WebExtension.PortDelegate {
                    override fun onPortMessage(message: Any, source: WebExtension.Port) {
                        if (message is JSONObject) port.receive(link, message)
                    }

                    override fun onDisconnect(source: WebExtension.Port) = port.disconnect(link)
                }
            )
        }
    }

    override fun onDisabledProcessSpawning() {
        spawning = false
    }

    /** Gecko stops restarting an extension process that failed a few times. A page needs it. */
    private fun revive() {
        if (!spawning) {
            spawning = true
            controller.enableExtensionProcessSpawning()
        }
        if (phase.value == GeckoProtection.Unavailable) start()
    }

    /** Call this right after opening the session. */
    fun guard(session: GeckoSession, context: String, filter: PageFilter, sink: FilterSink) =
        Guard(checkNotNull(SessionName.of(session)), { context }, filter, sink)

    /** Ordinary Spaces share sign-ins, and so a Gecko context, but not their blocking switch. */
    fun guardShared(session: GeckoSession, context: String, filter: PageFilter, sink: FilterSink) =
        Guard(checkNotNull(SessionName.of(session)), { "$context/${filter.space}" }, filter, sink)

    /** Null if the extension refused, or never answered. Close it with the session. */
    suspend fun unfiltered(
        session: GeckoSession,
        url: String,
        ended: () -> Unit,
    ): AutoCloseable? {
        val name = SessionName.of(session) ?: return null
        revive()
        if (!awaitGeckoProtection(phase) { phase.value }) return null
        withTimeoutOrNull(10_000) { port.changes.first { port.connected } } ?: return null
        val answer = CompletableDeferred<Boolean>()
        port.openUnfiltered(name, url, ended, answer::complete)
        if (withTimeoutOrNull(10_000) { answer.await() } != true) {
            port.closeUnfiltered(name)
            return null
        }
        return AutoCloseable { port.closeUnfiltered(name) }
    }

    inner class Guard(
        private val session: String,
        private val key: () -> String,
        private val filter: PageFilter,
        private val sink: FilterSink,
    ) : AutoCloseable {
        private var bound: String? = null
        private var closed = false

        /** Hands over the newest rules. Only the open Space itself can supply them. */
        private suspend fun supply(): Boolean {
            val filters = filter.opened() ?: return false
            val space = filter.space
            val context = key()
            val rules = withContext(Dispatchers.IO) { runCatching { filters.gecko(space) } }
            // The Space can lock while its rules were being collected.
            if (closed || filter.now !== filters) return false
            port.rules(context, rules.getOrElse { return false })
            if (bound == null) port.bind(session, context, sink) else port.move(session, context)
            bound = context
            return true
        }

        val ready
            get() = phase.value == GeckoProtection.Ready && port.gate(session) == GeckoProtection.Ready

        /** A damaged file gives way to the one before it, and that one to the shipped lists. */
        private suspend fun settle(newest: Boolean): Boolean {
            repeat(3) {
                if (!supply()) return false
                val context = checkNotNull(bound)
                val ready = port.awaitReady(session, context, newest, ::recover)
                if (closed) return false
                if (ready) return true
                val bad = port.damaged(context) ?: return false
                val filters = filter.now ?: return false
                withContext(Dispatchers.IO) { runCatching { filters.refuse(bad) } }
            }
            return false
        }

        /** True once this page may load. */
        suspend fun prepare(): Boolean {
            if (ready) return true
            revive()
            if (!awaitGeckoProtection(phase) { phase.value }) return false
            return settle(newest = false)
        }

        /** True once the next document gets the newest settings of its Space. */
        suspend fun renew(): Boolean {
            if (closed) return false
            if (bound == null) return prepare()
            return settle(newest = true)
        }

        fun openStopped() = port.openStopped(session)

        override fun close() {
            if (closed) return
            closed = true
            if (bound != null) port.unbind(session)
        }
    }
}
