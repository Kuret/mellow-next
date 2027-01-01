package app.mellownext.lab

import android.view.ViewGroup
import android.widget.FrameLayout
import app.mellownext.core.Action
import app.mellownext.core.FilterOutcome
import app.mellownext.core.FilterReport
import app.mellownext.core.Page
import app.mellownext.core.Session
import app.mellownext.core.Visit
import kotlinx.coroutines.*

internal enum class FilterIssue(val explanation: String) {
    Startup("The blocker didn’t start, so the test page stayed closed."),
    Page("The local test page couldn’t load."),
    Timeout("The check timed out."),
    Setup("Couldn’t prepare the local check."),
}

internal class FilterFailure(val issue: FilterIssue) : IllegalStateException(issue.explanation)

// Use the regular tab and isolated Space creation paths. Never hand a browser
// profile to a test engine or load an address supplied by another application.
internal suspend fun filterVisit(
    session: Session,
    engine: Engine,
    isolated: Boolean,
    records: StorageRecords,
    filters: Filters? = null,
    sample: suspend (MobileTab, String) -> FilterReport,
): FilterReport =
    checkVisit(session, engine, isolated, records, Session::filterPage, filters) { _, tab, id, _ ->
        sample(tab, id)
    }

internal suspend fun <T> checkVisit(
    session: Session,
    engine: Engine,
    isolated: Boolean,
    records: StorageRecords,
    create: (Session) -> Page,
    filters: Filters? = null,
    sample: suspend (BrowserState, MobileTab, String, Visit) -> T,
): T {
    val profiles = engine == Engine.Chromium
    val spaces = BrowserPartitions(BrowserState(session, profiles = profiles), filters = filters)
    try {
        if (isolated) spaces.open(null, "Field", profiles)
        val state = spaces.current
        check(state.separate == isolated)
        val (probe, visit) =
            withContext(Dispatchers.IO) {
                val probe = create(session)
                val opened = state.core.openUrl(state.side.spaceId, probe.url)
                if (profiles) state.core.perform(Action.TAB_ENGINE, opened.id, engine.name)
                probe to opened
            }
        state.observe()
        state.select(visit.id)
        state.drain()
        val tab = checkNotNull(state.current)
        check(tab.id == visit.id && tab.url == probe.url && tab.engine == engine)
        check((tab.privateContext != null) == (isolated && !profiles))
        if (!isolated || profiles) {
            val sites = checkNotNull(state.sites)
            if (isolated) check(tab.partition?.profile == sites.webView)
            else check(tab.sites === sites)
            records.record(sites, engine)
        }
        return sample(state, tab, probe.id, visit)
    } finally {
        spaces.close()
    }
}

internal suspend fun renderFilterPage(
    frame: FrameLayout,
    session: Session,
    tab: MobileTab,
    id: String,
    driver: NativePage,
): FilterReport {
    tab.driver = driver
    val view = driver.attach(frame.context)
    try {
        frame.addView(view)
        tab.lifecycle(true, true)
        return withTimeoutOrNull(45_000) {
            var found: FilterReport
            do {
                if (!tab.alive || tab.failure != null)
                    throw FilterFailure(
                        if (tab.failure == BLOCKER_FAILED) FilterIssue.Startup else FilterIssue.Page
                    )
                found = session.filterReport(id) ?: throw FilterFailure(FilterIssue.Page)
                if (found.scripts != FilterOutcome.WAITING) break
                delay(35)
            } while (true)
            found
        } ?: throw FilterFailure(FilterIssue.Timeout)
    } finally {
        (view.parent as? ViewGroup)?.removeView(view)
        driver.release(view)
    }
}
