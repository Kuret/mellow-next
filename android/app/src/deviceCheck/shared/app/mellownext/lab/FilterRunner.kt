package app.mellownext.lab

import android.view.ViewGroup
import android.widget.FrameLayout
import app.mellownext.core.Action
import app.mellownext.core.FilterOutcome
import app.mellownext.core.FilterReport
import app.mellownext.core.Page
import app.mellownext.core.Session
import app.mellownext.core.Visit
import java.io.File
import kotlinx.coroutines.*

internal val LabApplication.filterTrial: FilterTrial
    get() {
        check(packageName == "app.mellownext.checks")
        return FilterTrial(File(noBackupFilesDir, "filter-check"))
    }

internal enum class FilterIssue(val explanation: String) {
    Download("Couldn’t install the signed copy of uBlock Origin."),
    Startup("The installed extension didn’t start on the first page."),
    Removal("Couldn’t confirm removal. Reopen Mellow Checks and try removing the test copy again."),
    Warm("GeckoView had already started. Run the check again from the installation step."),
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

private class FilterRunner(
    private val app: LabApplication,
    private val frame: FrameLayout,
    private val session: Session,
    private val records: StorageRecords,
) : FilterDevice {
    private val blocker
        get() = app.blocker

    private suspend fun settled() {
        while (!blocker.inspected || blocker.busy) delay(50)
        if (blocker.inspectionFailed) throw FilterFailure(FilterIssue.Setup)
    }

    private val installed
        get() =
            blocker.running && blocker.ready && blocker.extension?.metaData?.version == UBO_VERSION

    override suspend fun install() {
        withTimeoutOrNull(60_000) {
            settled()
            if (blocker.extension != null) throw FilterFailure(FilterIssue.Setup)
            blocker.install()
            settled()
            if (blocker.extension == null) throw FilterFailure(FilterIssue.Download)
            while (!installed) delay(50)
        } ?: throw FilterFailure(FilterIssue.Timeout)
    }

    override suspend fun remove() {
        withTimeoutOrNull(60_000) {
            settled()
            if (blocker.extension != null) {
                blocker.remove()
                settled()
            }
            if (blocker.extension != null) throw FilterFailure(FilterIssue.Removal)
        } ?: throw FilterFailure(FilterIssue.Removal)
    }

    override suspend fun visit(step: FilterStep): FilterReport {
        if (step == FilterStep.First && app.geckoStarted) throw FilterFailure(FilterIssue.Warm)
        return filterVisit(session, Engine.Gecko, step == FilterStep.Private, records) { tab, id ->
            val startupFailed = { step != FilterStep.Control && !installed }
            val report =
                renderFilterPage(frame, session, tab, id, GeckoPage(tab, blocker), startupFailed)
            if (step == FilterStep.Control) {
                if (blocker.extension != null) throw FilterFailure(FilterIssue.Removal)
            } else if (!installed) throw FilterFailure(FilterIssue.Startup)
            report
        }
    }
}

internal suspend fun renderFilterPage(
    frame: FrameLayout,
    session: Session,
    tab: MobileTab,
    id: String,
    driver: NativePage,
    startupFailed: () -> Boolean = { false },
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
                        if (startupFailed()) FilterIssue.Startup else FilterIssue.Page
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

internal suspend fun checkFilters(
    frame: FrameLayout,
    phase: FilterPhase,
    removeOnly: Boolean,
    progress: (FilterStep) -> Unit,
    receive: (FilterSample) -> Unit,
) =
    withCheckSession(frame) { session, app ->
        val records = StorageRecords(File(app.noBackupFilesDir, "filter-profiles"))
        try {
            app.filterTrial.run(
                phase,
                removeOnly,
                FilterRunner(app, frame, session, records),
                progress,
                receive,
            )
        } finally {
            // Clearing an old context starts Gecko. Do it after the cold measurement.
            withContext(NonCancellable) { records.clear(app::eraseSites) }
        }
    }
