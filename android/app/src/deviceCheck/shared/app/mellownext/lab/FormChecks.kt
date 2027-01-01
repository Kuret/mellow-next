package app.mellownext.lab

import android.view.ViewGroup
import android.widget.FrameLayout
import androidx.compose.runtime.*
import androidx.webkit.WebViewFeature
import app.mellownext.core.FormStatus
import app.mellownext.core.Session
import app.mellownext.core.Visit
import java.io.File
import kotlinx.coroutines.*

internal data class FormLine(
    val engine: Engine,
    val status: CheckStatus = CheckStatus.Idle,
    val stage: FormStatus = FormStatus.LOADING,
) {
    val title
        get() = if (engine == Engine.Gecko) "GeckoView" else "Chromium"

    val detail
        get() =
            when (status) {
                CheckStatus.Idle -> "Ready to submit a test form."
                CheckStatus.Passed ->
                    "Back kept the original receipt on this device. Forward shared the separate visit to the same address."
                CheckStatus.Unavailable ->
                    "This version of System WebView lacks separate profiles or navigation tracking."
                CheckStatus.Stopped -> "The check stopped before it finished."
                CheckStatus.Failed ->
                    when (stage) {
                        FormStatus.SHARED_RESULT ->
                            "The engine marked the receipt for sharing or the shared tab changed during the form check."
                        FormStatus.FOLLOWING -> "The next link didn’t update the shared tab."
                        FormStatus.HISTORY ->
                            "Couldn’t confirm the two visits with Back and Forward."
                        FormStatus.FORWARD_UNCONFIRMED ->
                            "Couldn’t confirm that Forward shared the separate visit."
                        FormStatus.REVIEWING -> "Couldn’t confirm the receipt’s second address."
                        else -> "Couldn’t complete the form check."
                    }
                CheckStatus.Running ->
                    when (stage) {
                        FormStatus.LOADING -> "Opening the test form"
                        FormStatus.SUBMITTING -> "Checking the receipt after a redirect"
                        FormStatus.REVIEWING -> "Checking the receipt’s second address"
                        FormStatus.FOLLOWING -> "Following an ordinary link"
                        FormStatus.HISTORY,
                        FormStatus.FORWARD_UNCONFIRMED -> "Checking Back and Forward"
                        else -> "Clearing the test profile"
                    }
            }
}

/** Only a run that reached its time limit can blame Forward for the missing visit. */
private fun FormLine.interrupted() =
    copy(
        status = CheckStatus.Failed,
        stage = if (stage == FormStatus.FORWARD_UNCONFIRMED) FormStatus.HISTORY else stage,
    )

internal class FormChecks {
    var running by mutableStateOf(false)
        private set

    var rows by mutableStateOf(Engine.entries.map(::FormLine))
        private set

    val hasReport
        get() = !running && rows.none { it.status == CheckStatus.Idle }

    fun report(sdk: Int) = "Mellow Checks · Android API $sdk · Form privacy\n\n" + summary()

    fun summary(): String {
        check(hasReport)
        return buildList {
                for (row in rows) add("${row.title} · ${row.status.label}\n${row.detail}")
            }
            .joinToString("\n\n")
    }

    suspend fun run(
        available: (Engine) -> Boolean,
        exercise: suspend (Engine, (FormStatus) -> Unit) -> Unit,
    ) {
        if (running) return
        rows = Engine.entries.map(::FormLine)
        running = true
        try {
            for (engine in Engine.entries) {
                currentCoroutineContext().ensureActive()
                fun change(update: (FormLine) -> FormLine) {
                    rows = rows.map { if (it.engine == engine) update(it) else it }
                }
                try {
                    if (!available(engine)) {
                        change { it.copy(status = CheckStatus.Unavailable) }
                        continue
                    }
                    change { it.copy(status = CheckStatus.Running) }
                    exercise(engine) { next -> change { it.copy(stage = next) } }
                    currentCoroutineContext().ensureActive()
                    change {
                        val passed = it.stage == FormStatus.PASSED
                        it.copy(status = if (passed) CheckStatus.Passed else CheckStatus.Failed)
                    }
                } catch (e: CancellationException) {
                    throw e
                } catch (_: LinkageError) {
                    change { it.interrupted() }
                } catch (_: Exception) {
                    change { it.interrupted() }
                }
            }
        } finally {
            rows = rows.map {
                if (it.status == CheckStatus.Idle || it.status == CheckStatus.Running)
                    it.copy(status = CheckStatus.Stopped)
                else it
            }
            running = false
        }
    }
}

internal fun canCheckForms(engine: Engine) =
    canCheck(engine) &&
        (engine != Engine.Chromium ||
            WebViewFeature.isFeatureSupported(WebViewFeature.NAVIGATION_LISTENER))

internal suspend fun checkFormPrivacy(
    frame: FrameLayout,
    engine: Engine,
    progress: (FormStatus) -> Unit,
) =
    withCheckSession(frame) { session, app ->
        val records = StorageRecords(File(app.noBackupFilesDir, "form-profiles"))
        records.use(app::eraseSites) {
            checkVisit(session, engine, false, records, Session::formPage, app.filters) { state, tab, id, initial
                ->
                val driver =
                    when (engine) {
                        Engine.Chromium -> ChromiumPage(tab)
                        Engine.Gecko -> GeckoPage(tab, app.blocker)
                    }
                tab.driver = driver
                val view = driver.attach(frame.context)
                try {
                    frame.addView(view)
                    tab.lifecycle(true, true)
                    withTimeoutOrNull(45_000) {
                        observeSubmission(state, tab, id, initial, progress)
                    }
                } finally {
                    (view.parent as? ViewGroup)?.removeView(view)
                    driver.release(view)
                }
            }
        }
    }

private suspend fun observeSubmission(
    state: BrowserState,
    tab: MobileTab,
    id: String,
    initial: Visit,
    progress: (FormStatus) -> Unit,
) {
    do {
        state.drain()
        check(state.current === tab && tab.alive && tab.failure == null)
        if (tab.hasCommit && !tab.loading) {
            val result = state.core.formProgress(id, initial, tab.url, !tab.localResult)
            progress(result)
            if (
                result == FormStatus.PASSED ||
                    result == FormStatus.INVALID ||
                    result == FormStatus.SHARED_RESULT
            )
                return
        }
        delay(35)
    } while (true)
}
