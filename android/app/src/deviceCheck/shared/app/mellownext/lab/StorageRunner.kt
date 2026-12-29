package app.mellownext.lab

import android.graphics.Color
import android.view.ViewGroup
import android.widget.FrameLayout
import androidx.core.graphics.get
import androidx.webkit.WebViewFeature
import app.mellownext.core.Evidence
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
    Icon("GeckoView returned an unexpected site icon."),
    Requests("The page loaded an unexpected number of times."),
    Timeout("The page took more than 45 seconds to report its result."),
    Closed("The test page closed or failed to load."),
    Setup("The check could not finish setup."),
}

internal class StorageFailure(val issue: StorageIssue) : IllegalStateException(issue.explanation)

// Each URL belongs to exactly one tab and is visited twice (open and reload).
// The server independently checks the cookie sent by the renderer.
internal fun Evidence.problem(requests: UInt, restoredAtOpen: Boolean): StorageIssue? {
    require(requests in 1u..2u)
    val expectFresh = if (restoredAtOpen) 0u else 1u
    return when {
        leaks != 0u -> StorageIssue.Crossed
        ready != requests -> StorageIssue.Requests
        stored != requests -> StorageIssue.Unavailable
        fresh != expectFresh || restored != requests - expectFresh ->
            if (fresh < expectFresh) StorageIssue.NotFresh else StorageIssue.Missing
        reusedTab != requests - 1u -> StorageIssue.WrongTab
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
        found.problem(requests, restoredAtOpen)?.let { throw StorageFailure(it) }
        found.engineMajor
    } ?: throw StorageFailure(StorageIssue.Timeout)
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
    val stores = mutableMapOf<String, MobileSites>()
    try {
        StorageTrial(
                origin,
                engine,
                app::eraseSites,
                onVisit = { step ->
                    check(step.ordinal == report.visit)
                    report = report.copy(step = step)
                    progress(report)
                },
            ) { tab, probe, restored ->
                tab.sites?.let { stores[it.key] = it }
                val driver = actions.factory(tab)
                tab.driver = driver
                val view = driver.attach(frame.context)
                try {
                    frame.addView(view)
                    tab.lifecycle(true, true)
                    val major = verify(origin, probe.id, tab, 1u, restored)
                    report = report.copy(major = major)
                    progress(report)
                    tab.refresh()
                    verify(origin, probe.id, tab, 2u, restored)
                    if (engine == Engine.Gecko && !expectedIcon(tab)) wrongIcon = true
                } finally {
                    (view.parent as? ViewGroup)?.removeView(view)
                    driver.release(view)
                }
            }
            .run()
        check(report.visit == visitCount)
        if (wrongIcon) throw StorageFailure(StorageIssue.Icon)
    } finally {
        // A provider can defer deleting an open named profile until restart.
        // Never reuse its ID, even if an earlier run was cancelled.
        withContext(NonCancellable) {
            withTimeoutOrNull(12_000) {
                for (site in stores.values) {
                    try {
                        app.eraseSites(site, separate = engine == Engine.Chromium)
                    } catch (e: CancellationException) {
                        throw e
                    } catch (_: Exception) {
                        // Only the disposable checks package owns these markers.
                    }
                }
            }
        }
    }
}
