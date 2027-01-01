package app.mellownext.lab

import android.widget.FrameLayout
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
                                filters = app.filters,
                                onVisit = {
                                    check(it == restartVisits[next++])
                                    step = it
                                    update(RestartProgress(engine, step, major))
                                },
                                record = { profile, owner ->
                                    records.record(profile, owner)
                                    if (owner == Engine.Chromium) touched.add(profile.webView)
                                },
                                stop = { spaces ->
                                    if (engine == Engine.Chromium) {
                                        // Pause locks the protected Space first. Stop then
                                        // flushes the remaining ordinary and isolated stores.
                                        check(spaces.current.protectedSpace)
                                        val secret = checkNotNull(spaces.current.sites)
                                        spaces.expireProtected(force = true)
                                        val kept = spaces.saveCookies()
                                        check(secret.cookieWrite?.await() == true)
                                        check(secret !in kept)
                                        val ordinary = checkNotNull(spaces.root.sites)
                                        check(kept.count { it === ordinary } == 1)
                                        val isolated = kept.filter { it !== ordinary }
                                        check(isolated.size == 2)
                                        check(
                                            touched.size == 4 &&
                                                (kept + secret).map { it.webView }.toSet() ==
                                                    touched
                                        )
                                    }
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
        result
    }
}
