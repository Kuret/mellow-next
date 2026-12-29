package app.mellownext.lab

import android.widget.FrameLayout
import androidx.webkit.ProfileStore
import androidx.webkit.WebViewFeature
import app.mellownext.core.Session
import java.io.File
import kotlinx.coroutines.*

internal data class RestartProgress(val engine: Engine, val step: StorageStep, val major: UInt)

internal val LabApplication.restartTests: RestartStorage
    get() {
        check(packageName == "app.mellownext.checks")
        return RestartStorage(File(noBackupFilesDir, "restart-check"))
    }

internal suspend fun checkRestart(
    frame: FrameLayout,
    phase: RestartPhase,
    update: (RestartProgress) -> Unit,
): RestartPhase {
    val app = frame.context.applicationContext as LabApplication
    val storage = app.restartTests
    val actions = MobileActions(extension = { app.blocker })
    return storage.run(phase, app::eraseSites, ::canCheck) { engine, home, previous, records ->
        val touched = mutableSetOf<String>()
        val result =
            withContext(Dispatchers.IO) {
                Session.open(home.absolutePath, null).use { origin ->
                    withContext(Dispatchers.Main) {
                        var next = 0
                        var step = StorageStep.First
                        var major = 0u
                        val trial =
                            StorageTrial(
                                origin,
                                engine,
                                app::eraseSites,
                                onVisit = {
                                    check(it == restartVisits[next++])
                                    step = it
                                    update(RestartProgress(engine, step, major))
                                },
                                record = { profile, owner ->
                                    records.record(profile, owner)
                                    if (owner == Engine.Chromium) touched.add(profile.webView)
                                },
                            ) { tab, probe, restored ->
                                // Only the second ordinary Space shares an already-open session.
                                // A reopened profile should still have its persistent cookie.
                                samplePage(
                                    actions,
                                    frame,
                                    origin,
                                    tab,
                                    probe,
                                    restored,
                                    sessionAtOpen = step == StorageStep.Another,
                                ) {
                                    major = it
                                    update(RestartProgress(engine, step, major))
                                }
                            }
                        val fixtures = trial.restart(previous)
                        check(next == restartVisits.size)
                        fixtures
                    }
                }
            }
        if (engine == Engine.Chromium && previous == null) {
            check(touched.size == 4)
            if (WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)) {
                val manager = ProfileStore.getInstance()
                for (name in touched) {
                    val profile = checkNotNull(manager.getProfile(name))
                    check(profile.name == name)
                    val cookies = profile.cookieManager
                    withContext(Dispatchers.IO) { cookies.flush() }
                }
            } else throw StorageFailure(StorageIssue.Setup)
        }
        result
    }
}
