package app.mellownext.lab

import app.mellownext.core.LabException
import app.mellownext.core.Session
import java.util.IdentityHashMap
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/**
 * The app's one link to the shared blocker. All sessions use the same list store. Each open Space
 * keeps its own settings, and its rules leave memory when it locks. Runs on the main thread.
 */
internal class Filters(
    private val scope: CoroutineScope,
    private val folders: () -> FilterFolders,
    private val open: (Session, FilterFolders) -> SpaceFilters = ::CoreFilters,
    private val io: CoroutineDispatcher = Dispatchers.IO,
) {
    private class Connection(val owner: Session) {
        val state = MutableStateFlow<FilterState>(FilterState.Opening)
        var job: Job? = null
        var closed = false
    }

    private val connections = IdentityHashMap<Session, Connection>()
    private val order = Mutex()
    private var network: Pair<Boolean, Boolean>? = null

    /** The ordinary session must come first. A child uses the store that it opened. */
    fun connect(session: Session): StateFlow<FilterState> {
        connections[session]?.let { if (it.state.value != FilterState.Failed) return it.state }
        val connection = connections.getOrPut(session) { Connection(session) }
        connection.state.value = FilterState.Opening
        connection.job = scope.launch {
            val filters =
                order.withLock {
                    withContext(io) {
                        runCatching { open(session, folders()) }
                            .onFailure { if (it is CancellationException) throw it }
                            .getOrNull()
                    }
                }
            if (filters == null) {
                connection.state.value = FilterState.Failed
                return@launch
            }
            if (connection.closed) {
                withContext(NonCancellable + io) { filters.close() }
                return@launch
            }
            network?.let { (metered, online) -> filters.network(metered, online) }
            connection.state.value = FilterState.Open(filters)
        }
        return connection.state
    }

    /** Call this when a Space locks or a profile closes. */
    fun disconnect(session: Session) {
        val connection = connections.remove(session) ?: return
        connection.closed = true
        val filters = (connection.state.value as? FilterState.Open)?.filters
        connection.state.value = FilterState.Failed
        if (filters != null) scope.launch(NonCancellable + io) { filters.close() }
    }

    /** The blocker for a page that belongs to no Space. */
    fun loose(session: () -> Session): PageFilter {
        val state = MutableStateFlow<FilterState>(FilterState.Opening)
        scope.launch {
            val core = withContext(io) { runCatching { session() }.getOrNull() }
            val found = core?.let { connect(it).first { next -> next != FilterState.Opening } }
            state.value =
                if (found is FilterState.Open) FilterState.Open(LooseFilters(found.filters))
                else FilterState.Failed
        }
        return PageFilter(state)
    }

    fun network(metered: Boolean, online: Boolean) {
        val next = metered to online
        if (network == next) return
        network = next
        // Every session reports to the same store, so one of them is enough.
        connections.values
            .firstNotNullOfOrNull { (it.state.value as? FilterState.Open)?.filters }
            ?.network(metered, online)
    }
}

private const val DEFAULT_OVERLAY = """{"enabled":true,"sites":[],"rules":"","trusted":false}"""

/**
 * Rules for a page outside every Space, such as a Preview. It follows the ordinary settings. While
 * the session is hidden those are not available, and then only the lists apply.
 */
internal class LooseFilters(private val shared: SpaceFilters) : SpaceFilters by shared {
    private companion object {
        /** Only the name of a shared file with lists. Never anything of a Space. */
        @Volatile var lists: Pair<String, String>? = null
    }

    override fun gecko(space: String): PortRules =
        try {
            shared.gecko("").also { lists = it.base to it.path }
        } catch (e: LabException) {
            val (base, path) = lists ?: throw e
            PortRules(base, path, DEFAULT_OVERLAY)
        }

    override fun close() = Unit
}
