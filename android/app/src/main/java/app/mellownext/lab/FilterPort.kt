package app.mellownext.lab

import java.io.File
import java.io.InputStream
import java.security.MessageDigest
import java.util.Base64
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import org.json.JSONObject

/** The largest piece of a rules file in one message. The extension refuses a longer one. */
internal const val RULES_CHUNK = 192 * 1024

internal const val BLOCKER_PROTOCOL = 1

internal enum class PortRecovery { Wake, Reload }

/** GeckoView's native port in the app, a recording in the tests. */
internal interface FilterLink {
    fun send(message: JSONObject)

    fun close()
}

/** The compiled lists on disk, and everything else about one Space. Only memory holds the overlay. */
internal class PortRules(val base: String, val path: String, val overlay: String) {
    fun same(other: PortRules?) =
        other != null && base == other.base && path == other.path && overlay == other.overlay

    // Never let a log or a crash report print what the owner filters.
    override fun toString() = "PortRules($base)"
}

internal data class FilterHit(val host: String, val kind: String, val count: Long)

/** What the extension reports about one open page. */
internal interface FilterSink {
    /** Totals of the document on screen. `recent` holds only the rows that changed. */
    fun filtering(enabled: Boolean, blocked: Long, recent: List<FilterHit>)

    fun stopped(url: String)

    /** The stopped address may load now, once. */
    fun allowed(url: String)
}

/**
 * The app's end of the connection with the built-in blocker in GeckoView. A policy key names the
 * rules of one Space. Each open session is bound to one key, because ordinary Spaces share a Gecko
 * context. Runs on the main thread.
 */
internal class FilterPort(
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher = Dispatchers.IO,
    private val source: (String) -> InputStream = { File(it).inputStream() },
    private val clock: () -> Long = { System.nanoTime() / 1_000_000 },
) {
    private class Policy(var rules: PortRules) {
        var sent = 0L
        var ready = 0L
        var retried = false
        var failed = false
        var damaged = false
    }

    private class Binding(var context: String, val sink: FilterSink) {
        var ready = false
        var stopped: Pair<Int, String>? = null
        var opening: String? = null
    }

    /** A session that may load one page without rules. It has no policy and no binding. */
    private class Single(val answer: (Boolean) -> Unit, val ended: () -> Unit)

    private val policies = LinkedHashMap<String, Policy>()
    private val singles = LinkedHashMap<String, Single>()
    private val sessions = LinkedHashMap<String, Binding>()
    private var connection: FilterLink? = null
    // Do not send anything until this connection has spoken our protocol.
    private var link: FilterLink? = null
    private var generation = 0L
    private var transfer: Job? = null
    private val revision = MutableStateFlow(0L)
    private var active = clock()
    private var reloads = 0L

    /** Changes whenever `gate` or `applied` can have another answer. */
    val changes: StateFlow<Long>
        get() = revision

    val connected
        get() = link != null

    /**
     * A restarted extension can connect but stop answering. Close that port so the extension
     * reconnects and asks for the current policies and tabs again. Idle time before this request
     * does not count. All guards share the port, so always recheck after another guard acts.
     */
    suspend fun awaitReady(
        session: String,
        context: String,
        newest: Boolean,
        recover: (PortRecovery) -> Unit,
    ): Boolean = withTimeoutOrNull(45_000) {
        val start = clock()
        val initialReloads = reloads
        var woken = false
        while (sessions[session]?.context == context && context in policies) {
            val seen = revision.value
            when (gate(session)) {
                GeckoProtection.Ready -> if (!newest || applied(context)) return@withTimeoutOrNull true
                GeckoProtection.Unavailable -> return@withTimeoutOrNull false
                GeckoProtection.Checking -> Unit
            }
            val quiet = clock() - maxOf(start, active)
            val port = connection
            if (port == null && !woken && quiet >= 3_000) {
                woken = true
                recover(PortRecovery.Wake)
                continue
            }
            if (quiet >= 8_000) {
                if (port == null) {
                    // Gecko may restart its process without starting the background script.
                    // Give one reload to all pages already waiting for that connection.
                    if (reloads != initialReloads) return@withTimeoutOrNull false
                    reloads++
                    active = clock()
                    recover(PortRecovery.Reload)
                } else {
                    disconnect(port)
                    port.close()
                    woken = false
                }
                continue
            }
            val until = if (port == null && !woken) 3_000 else 8_000
            withTimeoutOrNull(until - quiet) { revision.first { it != seen } }
        }
        false
    } ?: false

    private fun changed() = revision.update { it + 1 }

    private fun message(type: String, vararg fields: Pair<String, Any>) =
        JSONObject().put("type", type).also { for ((name, value) in fields) it.put(name, value) }

    fun gate(session: String): GeckoProtection {
        val binding = sessions[session] ?: return GeckoProtection.Checking
        val policy = policies[binding.context] ?: return GeckoProtection.Checking
        return when {
            policy.failed -> GeckoProtection.Unavailable
            link == null || policy.ready == 0L || !binding.ready -> GeckoProtection.Checking
            else -> GeckoProtection.Ready
        }
    }

    /** True once the newest rules for this key are in use, and no longer just the previous ones. */
    fun applied(context: String): Boolean {
        val policy = policies[context] ?: return false
        return !policy.failed && link != null && policy.ready != 0L && policy.ready == policy.sent
    }

    /** The compiled file of this key if it is missing or doesn't match its name. */
    fun damaged(context: String) =
        policies[context]?.takeIf { it.damaged }?.rules?.base

    fun rules(context: String, next: PortRules) {
        val policy = policies[context]
        if (policy == null) policies[context] = Policy(next)
        else if (next.same(policy.rules) && !policy.failed) return
        else {
            policy.rules = next
            policy.failed = false
            policy.damaged = false
            policy.retried = false
        }
        send(context)
        changed()
    }

    private fun send(context: String) {
        val policy = policies[context] ?: return
        val port = link ?: return
        policy.sent = ++generation
        port.send(
            message(
                "rules",
                "context" to context,
                "generation" to policy.sent,
                "base" to policy.rules.base,
                "overlay" to JSONObject(policy.rules.overlay),
            )
        )
    }

    /** Call this right after the session opened and before it loads anything. */
    fun bind(session: String, context: String, sink: FilterSink) {
        sessions[session] = Binding(context, sink)
        announce(session)
        changed()
    }

    /** The page now belongs to another Space. The document on screen keeps its own rules. */
    fun move(session: String, context: String) {
        val binding = sessions[session] ?: return
        if (binding.context == context) return
        val previous = binding.context
        binding.context = context
        binding.ready = false
        announce(session)
        release(previous)
        changed()
    }

    private fun announce(session: String) {
        val binding = sessions[session] ?: return
        link?.send(message("tab", "session" to session, "context" to binding.context))
    }

    fun unbind(session: String) {
        val binding = sessions.remove(session) ?: return
        link?.send(message("closed", "session" to session))
        release(binding.context)
        changed()
    }

    private fun release(context: String) {
        if (sessions.values.none { it.context == context }) forget(context)
    }

    fun forget(context: String) {
        if (policies.remove(context) == null) return
        link?.send(message("forget", "context" to context))
        changed()
    }

    /** Ask for the page the owner wants to open anyway. `allowed` follows, or nothing at all. */
    fun openStopped(session: String): Boolean {
        val binding = sessions[session] ?: return false
        val port = link ?: return false
        val (tab, url) = binding.stopped ?: return false
        binding.stopped = null
        binding.opening = url
        port.send(
            message(
                "openStopped",
                "context" to binding.context,
                "tabId" to tab,
                "url" to url,
            )
        )
        return true
    }

    /** Only for a new private session with a context of its own. */
    fun openUnfiltered(
        session: String,
        url: String,
        ended: () -> Unit,
        answer: (Boolean) -> Unit,
    ) {
        val port = link
        if (port == null || session in sessions || session in singles) {
            answer(false)
            return
        }
        singles[session] = Single(answer, ended)
        port.send(message("openUnfiltered", "session" to session, "url" to url))
    }

    fun closeUnfiltered(session: String) {
        if (singles.remove(session) != null) link?.send(message("closed", "session" to session))
    }

    private fun single(session: String, message: JSONObject) {
        val page = singles[session] ?: return
        when (message.optString("type")) {
            "allowed" -> page.answer(true)
            "error" -> {
                singles.remove(session)
                page.answer(false)
            }
            "ended" -> page.ended()
        }
    }

    fun connect(port: FilterLink) {
        transfer?.cancel()
        connection = port
        link = null
        // A new extension process knows nothing. Nothing may load until it
        // confirms every policy and every session again.
        forgetAnswers()
    }

    fun disconnect(port: FilterLink) {
        if (connection !== port) return
        transfer?.cancel()
        connection = null
        link = null
        forgetAnswers()
    }

    private fun forgetAnswers() {
        active = clock()
        // The exception was known only to the process that went away.
        val open = singles.values.toList()
        singles.clear()
        open.forEach { it.ended() }
        for (policy in policies.values) {
            policy.ready = 0
            policy.failed = false
            policy.retried = false
        }
        for (binding in sessions.values) {
            binding.ready = false
            binding.stopped = null
            binding.opening = null
        }
        changed()
    }

    fun receive(port: FilterLink, message: JSONObject) {
        if (connection !== port) return
        if (message.optString("type") == "hello") {
            if (message.optInt("version") != BLOCKER_PROTOCOL) return
            link = port
            forgetAnswers()
            policies.keys.toList().forEach(::send)
            sessions.keys.toList().forEach(::announce)
            return
        }
        if (link !== port) return
        if (message.optBoolean("unfiltered")) {
            (message.opt("session") as? String)?.let { single(it, message) }
            return
        }
        val context = message.opt("context") as? String
        val binding = (message.opt("session") as? String)?.let(sessions::get)
        when (message.optString("type")) {
            "ready" -> {
                val policy = policies[context] ?: return
                // An answer about older rules says nothing about the newest.
                if (message.optLong("generation") != policy.sent) return
                active = clock()
                policy.ready = policy.sent
                policy.retried = false
                changed()
            }
            "error" -> {
                val policy = policies[context] ?: return
                if (message.optLong("generation") != policy.sent) return
                // A transfer can break on its own. Rules that fail twice do not work.
                if (policy.retried) {
                    policy.failed = true
                    policy.ready = 0
                } else {
                    active = clock()
                    policy.retried = true
                    send(context!!)
                }
                changed()
            }
            "tabReady" ->
                if (binding != null && binding.context == context) {
                    active = clock()
                    binding.ready = true
                    changed()
                }
            "need" -> (message.opt("base") as? String)?.let { transfer(port, it) }
            "allowed" ->
                binding?.opening?.let {
                    binding.opening = null
                    binding.sink.allowed(it)
                }
            "event" -> if (binding != null) event(binding, message)
        }
    }

    private fun event(binding: Binding, message: JSONObject) {
        val event = message.optJSONObject("event") ?: return
        event.optJSONObject("Stopped")?.let {
            val url = it.optString("url")
            if (url.isEmpty()) return
            binding.stopped = message.optInt("tabId") to url
            binding.sink.stopped(url)
        }
        event.optJSONObject("Filtering")?.let {
            val rows = it.optJSONArray("recent")
            val recent = buildList {
                for (i in 0 until (rows?.length() ?: 0)) {
                    val row = rows?.optJSONObject(i) ?: continue
                    add(FilterHit(row.optString("host"), row.optString("kind"), row.optLong("count")))
                }
            }
            binding.sink.filtering(it.optBoolean("enabled"), it.optLong("blocked"), recent)
        }
    }

    private fun transfer(port: FilterLink, base: String) {
        transfer?.cancel()
        val path = policies.values.firstOrNull { it.rules.base == base }?.rules?.path ?: return
        transfer = scope.launch {
            val whole =
                try {
                    stream(port, base, path)
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    false
                }
            // The extension still waits for the last piece. Fail now, so the
            // app can go back to an earlier file instead of waiting with it.
            if (!whole && link === port) {
                for (policy in policies.values) if (policy.rules.base == base) {
                    policy.failed = true
                    policy.damaged = true
                    policy.ready = 0
                }
                changed()
            }
        }
    }

    /** Sends the pieces in order. Holds back the last one unless the whole file matches its name. */
    private suspend fun stream(port: FilterLink, base: String, path: String): Boolean {
        val input = withContext(io) { source(path) }
        try {
            val digest = MessageDigest.getInstance("SHA-256")
            var piece = withContext(io) { input.piece() } ?: return false
            var index = 0
            while (true) {
                val next = withContext(io) {
                    digest.update(piece)
                    input.piece()
                }
                if (next == null && digest.digest().toHex() != base) return false
                if (link !== port) return true
                active = clock()
                val data = withContext(io) { Base64.getEncoder().encodeToString(piece) }
                port.send(
                    message(
                        "chunk",
                        "base" to base,
                        "index" to index++,
                        "data" to data,
                        "last" to (next == null),
                    )
                )
                piece = next ?: return true
            }
        } finally {
            withContext(NonCancellable + io) { runCatching { input.close() } }
        }
    }
}

private fun InputStream.piece(): ByteArray? {
    val bytes = ByteArray(RULES_CHUNK)
    var used = 0
    while (used < bytes.size) {
        val n = read(bytes, used, bytes.size - used)
        if (n < 0) break
        used += n
    }
    return if (used == 0) null else bytes.copyOf(used)
}
