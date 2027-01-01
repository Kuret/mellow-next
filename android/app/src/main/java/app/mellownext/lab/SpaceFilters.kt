package app.mellownext.lab

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import app.mellownext.core.FilterPreview
import app.mellownext.core.FilterSettings
import app.mellownext.core.MobileDocument
import app.mellownext.core.MobileVerdict
import app.mellownext.core.RuleError
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeoutOrNull

internal const val BLOCKER_FAILED =
    "Mellow Next couldn’t load its blocking rules, so it didn’t open this page."

/** The site of a page, and what decides whether blocking is on there. */
internal data class SiteChoice(
    val site: String,
    /** The page's own host, when a choice for only that host makes sense. */
    val host: String?,
    val on: Boolean,
    val siteOn: Boolean? = null,
    val hostOn: Boolean? = null,
)

/**
 * The shared blocker as one open session sees it. The ordinary session covers every ordinary Space.
 * An isolated or protected Space has its own. Calls can read files, so make them off the main
 * thread. Only `check`, `active`, `document` and `selectors` are for the threads of an engine.
 */
internal interface SpaceFilters : AutoCloseable {
    /** True means that pages in this Space may load. */
    fun prepare(space: String): Boolean

    fun check(
        space: String,
        url: String,
        source: String,
        top: String,
        kind: String,
        method: String,
    ): MobileVerdict

    fun active(space: String, top: String): Boolean

    fun document(space: String, url: String, top: String): MobileDocument

    fun selectors(
        space: String,
        url: String,
        classes: List<String>,
        ids: List<String>,
    ): List<String>

    fun gecko(space: String): PortRules

    /** The compiled file is damaged. The next `gecko` names the one before it. */
    fun refuse(base: String)

    fun site(space: String, url: String): SiteChoice?

    fun settings(space: String): FilterSettings

    fun setEnabled(on: Boolean)

    fun setSpace(space: String, on: Boolean?)

    fun setSite(space: String, url: String, exact: Boolean, on: Boolean?)

    fun setList(id: String, on: Boolean)

    fun addList(url: String, title: String, trusted: Boolean)

    fun removeList(id: String)

    /** Saves the usable lines and returns the others. `opened` is the text before this edit. */
    fun saveRules(space: String, opened: String, text: String): List<RuleError>

    fun setRulesTrusted(space: String, on: Boolean)

    fun answerCookieLists(hide: Boolean)

    fun update(force: Boolean)

    fun network(metered: Boolean, online: Boolean)

    fun preview(url: String, trusted: Boolean): FilterPreview
}

internal sealed interface FilterState {
    data object Opening : FilterState

    data object Failed : FilterState

    class Open(val filters: SpaceFilters) : FilterState
}

/** Blocked requests of the document on screen. Kept in memory only. */
internal data class PageBlocking(
    val enabled: Boolean,
    val blocked: Long,
    val rows: List<FilterHit> = emptyList(),
) {
    /** A row holds the total for its host and kind, so a newer one replaces it. */
    fun with(enabled: Boolean, blocked: Long, recent: List<FilterHit>): PageBlocking {
        val changed = recent.associateBy { it.host to it.kind }
        val kept = rows.filter { (it.host to it.kind) !in changed }
        return PageBlocking(enabled, blocked, (changed.values + kept).take(MAX_ROWS))
    }

    companion object {
        const val MAX_ROWS = 100
    }
}

/** What an open page shares with the blocker of its Space. */
internal class PageFilter(
    val state: StateFlow<FilterState> = MutableStateFlow(FilterState.Failed),
    space: String = "",
) {
    /** Essentials follow the Space in which they are shown. */
    @Volatile
    var space = space
        set(value) {
            if (field == value) return
            field = value
            moved()
        }

    /** The engine of this page applies a changed Space, setting or list. */
    var moved: () -> Unit = {}

    /** Puts the newest rules in use for the next document. False if that failed. */
    var renew: (suspend () -> Boolean)? = null

    /** Opens the stopped page after the owner confirmed it. */
    var openStopped: (() -> Unit)? = null

    var blocking by mutableStateOf<PageBlocking?>(null)
    var stopped by mutableStateOf<String?>(null)

    suspend fun opened(timeout: Long = 15_000): SpaceFilters? =
        withTimeoutOrNull(timeout) { state.first { it != FilterState.Opening } }
            ?.let { it as? FilterState.Open }
            ?.filters

    val now
        get() = (state.value as? FilterState.Open)?.filters

    /** Another document is on screen. Its totals follow. */
    fun restarted() {
        blocking = null
        stopped = null
    }

    fun report(enabled: Boolean, blocked: Long, recent: List<FilterHit>) {
        blocking = (blocking ?: PageBlocking(enabled, 0)).with(enabled, blocked, recent)
    }
}
