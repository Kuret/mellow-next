package app.mellownext.lab

import android.graphics.Color
import android.view.ViewGroup
import android.widget.FrameLayout
import androidx.core.graphics.get
import androidx.webkit.WebViewFeature
import app.mellownext.core.Evidence
import app.mellownext.core.Page
import app.mellownext.core.Session
import java.io.File
import java.util.UUID
import kotlinx.coroutines.*

internal val visitCount = StorageStep.entries.size

internal enum class StorageIssue(val explanation: String) {
    Crossed("A page found data from another Space."),
    Unavailable("The page could not save all three kinds of site data."),
    Missing("The page did not find all the data it saved earlier."),
    NotFresh("The page expected an empty store and found existing data."),
    WrongTab("Session storage did not stay with its tab."),
    OldCookie("A session cookie survived the app restart."),
    LostCookie("A session cookie disappeared while the app was open."),
    Origin("The local test site couldn’t reopen on its original port."),
    Icon("GeckoView returned an unexpected site icon."),
    Requests("The page loaded an unexpected number of times."),
    Timeout("The page took more than 45 seconds to report its result."),
    Closed("The test page closed or failed to load."),
    Setup("The check could not finish setup."),
}

internal class StorageFailure(val issue: StorageIssue) : IllegalStateException(issue.explanation)

// Each URL belongs to exactly one tab and is visited twice (open and reload).
// The server independently checks the cookie sent by the renderer.
internal fun Evidence.problem(
    requests: UInt,
    restoredAtOpen: Boolean,
    sessionAtOpen: Boolean? = null,
): StorageIssue? {
    require(requests in 1u..2u)
    val expectFresh = if (restoredAtOpen) 0u else 1u
    return when {
        leaks != 0u -> StorageIssue.Crossed
        ready != requests -> StorageIssue.Requests
        stored != requests -> StorageIssue.Unavailable
        fresh != expectFresh || restored != requests - expectFresh ->
            if (fresh < expectFresh) StorageIssue.NotFresh else StorageIssue.Missing
        reusedTab != requests - 1u -> StorageIssue.WrongTab
        sessionAtOpen == false && reusedSession >= requests -> StorageIssue.OldCookie
        sessionAtOpen != null &&
            reusedSession != (if (sessionAtOpen) requests else requests - 1u) ->
            StorageIssue.LostCookie
        else -> null
    }
}

internal data class StorageProgress(val step: StorageStep? = null, val major: UInt = 0u) {
    val visit
        get() = (step?.ordinal ?: -1) + 1
}

// The local page links one black pixel. Only regular Gecko tabs run
// the navigation extension, which renders a 24x24 copy in the page.
private suspend fun expectedIcon(tab: MobileTab): Boolean {
    if (tab.privateContext != null) return tab.icon == null
    withTimeoutOrNull(4000) {
        while (tab.icon == null) delay(35)
    }
    val icon = tab.icon ?: return false
    return icon.width == 24 &&
        icon.height == 24 &&
        (0..23).all { y -> (0..23).all { x -> icon[x, y] == Color.BLACK } }
}

private suspend fun verify(
    origin: Session,
    id: String,
    tab: MobileTab,
    requests: UInt,
    restoredAtOpen: Boolean,
    sessionAtOpen: Boolean?,
): UInt {
    return withTimeoutOrNull(45_000) {
        var found: Evidence
        do {
            if (!tab.alive || tab.failure != null) throw StorageFailure(StorageIssue.Closed)
            found = origin.evidence(id) ?: throw StorageFailure(StorageIssue.Closed)
            if (found.leaks != 0u) throw StorageFailure(StorageIssue.Crossed)
            if (found.ready >= requests && !tab.loading) break
            delay(35)
        } while (true)
        found.problem(requests, restoredAtOpen, sessionAtOpen)?.let { throw StorageFailure(it) }
        found.engineMajor
    } ?: throw StorageFailure(StorageIssue.Timeout)
}

internal suspend fun samplePage(
    actions: MobileActions,
    frame: FrameLayout,
    origin: Session,
    tab: MobileTab,
    probe: Page,
    restored: Boolean,
    sessionAtOpen: Boolean? = null,
    onVersion: (UInt) -> Unit,
): Boolean {
    val driver = actions.factory(tab)
    tab.driver = driver
    val view = driver.attach(frame.context)
    try {
        frame.addView(view)
        tab.lifecycle(true, true)
        val major = verify(origin, probe.id, tab, 1u, restored, sessionAtOpen)
        onVersion(major)
        tab.refresh()
        verify(origin, probe.id, tab, 2u, restored, sessionAtOpen)
        return tab.engine != Engine.Gecko || expectedIcon(tab)
    } finally {
        (view.parent as? ViewGroup)?.removeView(view)
        driver.release(view)
    }
}

internal fun canCheck(engine: Engine) =
    engine == Engine.Gecko || WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)

/** Only the dedicated checks app may create test profiles on a phone. */
internal suspend fun withCheckSession(
    frame: FrameLayout,
    run: suspend (Session, LabApplication) -> Unit,
) {
    val app = frame.context.applicationContext as LabApplication
    check(app.packageName == "app.mellownext.checks")
    val directory = File(app.cacheDir, "device-check-" + UUID.randomUUID())
    withContext(Dispatchers.IO) {
        check(directory.mkdir())
        try {
            Session.open(directory.absolutePath, null).use { origin ->
                withContext(Dispatchers.Main) { run(origin, app) }
            }
        } finally {
            directory.deleteRecursively()
        }
    }
}

internal suspend fun checkSiteData(
    frame: FrameLayout,
    engine: Engine,
    progress: (StorageProgress) -> Unit = {},
) =
    withCheckSession(frame) { origin, app ->
        check(canCheck(engine))
        exercise(origin, app, frame, engine, progress)
    }

private suspend fun exercise(
    origin: Session,
    app: LabApplication,
    frame: FrameLayout,
    engine: Engine,
    progress: (StorageProgress) -> Unit,
) {
    val actions = MobileActions(extension = { app.blocker })
    var report = StorageProgress()
    var wrongIcon = false
    val stores = StorageRecords(File(app.noBackupFilesDir, "device-check-sites"))
    stores.use(app::eraseSites) {
        StorageTrial(
                origin,
                engine,
                app::eraseSites,
                record = stores::record,
                filters = app.filters,
                onVisit = { step ->
                    check(step.ordinal == report.visit)
                    report = report.copy(step = step)
                    progress(report)
                },
            ) { tab, probe, restored ->
                val icon =
                    samplePage(actions, frame, origin, tab, probe, restored) { major ->
                        report = report.copy(major = major)
                        progress(report)
                    }
                if (!icon) wrongIcon = true
            }
            .run()
        check(report.visit == visitCount)
        if (wrongIcon) throw StorageFailure(StorageIssue.Icon)
    }
}
