package app.mellownext.lab

import android.os.SystemClock
import androidx.compose.runtime.*
import app.mellownext.core.*
import kotlinx.coroutines.delay

internal interface ComparisonOutput {
    val hasKeyFocus: Boolean
        get() = false

    fun takeKeyFocus() = Unit

    fun region(window: android.view.Window): android.graphics.Rect? = null

    val pressing: Boolean
        get() = false

    fun deliver(step: ComparisonStep): Boolean

    fun cancel()
}

/** Test pages have no Session, no destination in the sidebar and no writer. */
internal class MobileComparison(
    val row: Row,
    lead: Engine,
    sites: MobileSites,
    private val retire: (MobileSites) -> Unit,
    private val time: () -> Long = SystemClock::uptimeMillis,
) {
    private val input = ComparisonInput(lead == Engine.Gecko)
    private val outputs = mutableStateListOf<ComparisonOutput?>(null, null)
    private var generation = 0L
    var closed = false
        private set

    var leader by mutableIntStateOf(if (lead == Engine.Gecko) 1 else 0)
        private set

    var reason by mutableStateOf<ComparisonPause?>(null)
        private set

    var problem by mutableStateOf<Int?>(null)
        private set

    var mismatchPoint by mutableStateOf<ComparisonPoint?>(null)
        private set

    var restarting by mutableStateOf(false)
        private set

    var resetError by mutableStateOf(false)
    var confirming by mutableStateOf(false)
        private set

    var inspection by mutableStateOf<FrameRequest?>(null)
        private set

    // The view retains this token only during the gesture that chooses
    // a field. A late release after Back or a layout change cannot edit.
    var fieldChoice by mutableStateOf<Any?>(null)
        private set

    private var until = 0L
    var ticking by mutableStateOf(false)
        private set

    val separate
        get() = reason == ComparisonPause.PAUSED

    private var used by mutableStateOf<Int?>(null)

    /** Back follows the leader, or the pane last touched or moved while separate. */
    val recent
        get() = used ?: leader

    /** One pane moved alone, or Back found no earlier page in it. */
    class HistoryNote(val pane: Int, val forward: Boolean, val moved: Boolean)

    var historyNote by mutableStateOf<HistoryNote?>(null)
        private set

    val engines = listOf(Engine.Chromium, Engine.Gecko)
    private val currentPages = mutableStateListOf(page(0, sites), page(1, sites))
    val pages: List<MobileTab>
        get() = currentPages

    private fun page(i: Int, sites: MobileSites) =
        MobileTab(
                row,
                engines[i],
                { _, _ -> },
                { _, _ -> },
                sites,
                comparison = ComparisonChannel({ invalidate(i, false) }, { interrupt(i, it) }),
            )
            .apply { mute(true) }

    fun canRetry(stopped: MobileTab): Boolean =
        !closed &&
            !confirming &&
            inspection == null &&
            pages.any { it === stopped } &&
            stopped.alive &&
            stopped.failure != null &&
            (stopped.comparison?.closed == true || (stopped.driver == null && !stopped.hasCommit))

    // Never replace a live page for a network, certificate or layout error.
    // Start from the original GET, independently of any redirect in either pane.
    fun retry(stopped: MobileTab, fresh: MobileSites): Boolean {
        if (!canRetry(stopped) || !fresh.testing || pages.any { it.sites?.key == fresh.key })
            return false
        val i = pages.indexOf(stopped)
        val old = requireNotNull(stopped.sites)
        val replacement = page(i, fresh)
        if (reason == null || (reason == ComparisonPause.PAGE && problem == i)) useSeparately()
        else reset()
        outputs[i]?.let { detach(i, it) }
        stopped.destroy()
        currentPages[i] = replacement
        // At first both engines share one cleanup record, but never a
        // cookie jar. A later retry can leave a record with no users.
        if (pages.none { it.sites === old }) retire(old)
        return true
    }

    private fun channel(pane: Int) = requireNotNull(pages[pane].comparison)

    val ready
        get() =
            !closed &&
                pages.all {
                    it.canReplace &&
                        it.hasCommit &&
                        it.activeOrigin != null &&
                        it.comparison?.ready == true
                } &&
                pages.first().url == pages.last().url

    private val idle
        get() =
            ready &&
                !confirming &&
                !ticking &&
                outputs.all { it != null && !it.pressing } &&
                input.settled()

    // Never capture an independent pane or a pending local form. A
    // request belongs to these views and this layout only.
    val canInspect
        get() = idle && !separate && fieldChoice == null && pages.none { it.edited }

    val canChooseField
        get() = idle && reason == null && inspection == null

    fun toggleField() {
        if (fieldChoice != null) fieldChoice = null else if (canChooseField) fieldChoice = Any()
    }

    fun sample(i: Int, choice: Any, x: Double, y: Double) {
        if (fieldChoice !== choice || i != leader) return
        fieldChoice = null
        if (!canChooseField) return
        pulse()
        apply(input.sampleText(i, x, y))
    }

    fun inspect() {
        if (inspection == null && canInspect) inspection = FrameRequest(leader)
    }

    fun stopInspection() {
        inspection = null
    }

    fun regions(window: android.view.Window, request: FrameRequest): List<android.graphics.Rect>? {
        if (inspection !== request || !canInspect) return null
        return outputs.map { it?.region(window) ?: return null }
    }

    fun attach(i: Int, output: ComparisonOutput) {
        if (closed) return
        if (outputs[i] !== output) {
            outputs[i]?.let { detach(i, it) }
            outputs[i] = output
        }
    }

    fun detach(i: Int, output: ComparisonOutput) {
        if (outputs[i] !== output) return
        invalidate(i, true)
        output.cancel()
        outputs[i] = null
    }

    fun invalidate(i: Int, layout: Boolean) {
        stopInspection()
        if (closed) return
        if (layout) channel(i).layoutChanged()
        reset()
        apply(input.invalidate(i, layout))
        // A finger can still be down in the view while it decides between a tap
        // and a scroll. No check has reached the shared input queue in that case.
        outputs.forEach { if (it?.pressing == true) it.cancel() }
    }

    fun interrupt(i: Int, why: ComparisonPause = ComparisonPause.INTERRUPTED) {
        stopInspection()
        if (closed || reason != null) return
        reset()
        apply(input.interrupt(i, why))
    }

    fun useSeparately() {
        if (closed || inspection != null) return
        reset()
        apply(input.pause())
    }

    fun use(i: Int) {
        if (!closed && separate && i in pages.indices) used = i
    }

    class Departure(val pane: Int, val forward: Boolean, val revision: Long)

    var leaving by mutableStateOf<Departure?>(null)
        private set

    class ReturnStep(val revisions: List<Long>)

    var returning by mutableStateOf<ReturnStep?>(null)
        private set

    val canReturn
        get() =
            !closed &&
                reason != null &&
                !confirming &&
                inspection == null &&
                pages.all {
                    it.alive &&
                        !it.loading &&
                        it.failure == null &&
                        it.driver != null &&
                        it.comparison?.closed == false
                }

    fun requestReturn() {
        if (!canReturn) return
        returning = ReturnStep(pages.indices.map { channel(it).revision })
        confirming = true
    }

    // Keep the live engines and their own cookies. Only the original GET
    // belongs to both panes. Neither engine supplies the other's address.
    fun confirmReturn(step: ReturnStep) {
        if (returning !== step) return
        returning = null
        confirming = false
        if (!canReturn || pages.indices.any { channel(it).revision != step.revisions[it] }) return
        useSeparately()
        historyNote = null
        used = null
        // Gecko's start signal arrives asynchronously. Block linking now,
        // including a second tap before the next frame.
        pages.forEach { it.loading = true }
        pages.forEach { it.driver?.go(row.url) }
    }

    fun canTravel(i: Int, forward: Boolean): Boolean {
        val page = pages.getOrNull(i) ?: return false
        return !closed &&
            page.alive &&
            page.driver != null &&
            page.comparison?.closed != true &&
            if (forward) page.forward else page.back
    }

    // Each engine walks its own history. Never repeat a browser control
    // in the other pane or load one engine's address in the other.
    fun travel(i: Int, forward: Boolean): Boolean {
        if (confirming || inspection != null || !canTravel(i, forward)) return false
        val linked = !separate
        if (linked) useSeparately()
        if (!separate) return false
        used = i
        val page = pages[i]
        if (page.edited || page.localResult) {
            historyNote = null
            confirming = true
            leaving = Departure(i, forward, channel(i).revision)
        } else {
            historyNote = if (linked) HistoryNote(i, forward, true) else null
            page.travel(forward)
        }
        return true
    }

    fun confirmTravel(step: Departure) {
        if (leaving !== step) return
        leaving = null
        confirming = false
        if (
            separate &&
                canTravel(step.pane, step.forward) &&
                channel(step.pane).revision == step.revision
        )
            pages[step.pane].travel(step.forward)
    }

    /** False leaves Back to the caller: an open overlay, or no pane has an earlier page. */
    fun back(): Boolean {
        if (closed || fieldChoice != null || inspection != null || confirming) return false
        val i = recent
        if (travel(i, false)) return true
        // Closing here would also discard the history of the other pane.
        if (pages.indices.none { it != i && canTravel(it, false) }) return false
        historyNote = HistoryNote(i, false, false)
        return true
    }

    fun forget(note: HistoryNote) {
        if (historyNote === note) historyNote = null
    }

    fun canLead(i: Int) =
        i in pages.indices &&
            i != leader &&
            ready &&
            reason == null &&
            !confirming &&
            inspection == null

    fun chooseLeader(i: Int) {
        if (
            !canLead(i) ||
                outputs.any { it?.pressing == true } ||
                pages.any { it.comparison?.busy == true }
        )
            return
        val moveFocus = outputs[leader]?.hasKeyFocus == true
        link(i)
        if (moveFocus && leader == i && reason == null) outputs[i]?.takeKeyFocus()
    }

    fun link(i: Int) {
        if (!ready || i !in pages.indices || confirming || inspection != null) return
        val wasSeparate = separate
        reset()
        apply(input.resume(i))
        if (wasSeparate) outputs.forEach { it?.cancel() }
    }

    /** Give a redirect or history update time to arrive in the slower renderer. */
    fun checkAddresses() {
        if (closed || pages.any { it.loading && it.failure == null } || ready) return
        val i =
            pages
                .indexOfFirst { it.failure != null || !it.canReplace || it.activeOrigin == null }
                .takeIf { it >= 0 }
        when {
            i != null -> interrupt(i, ComparisonPause.PAGE)
            pages[0].url != pages[1].url -> interrupt(1 - leader, ComparisonPause.PAGE)
            else ->
                interrupt(
                    pages.indexOfFirst { it.comparison?.ready != true }.coerceAtLeast(0),
                    ComparisonPause.TIMEOUT,
                )
        }
    }

    private fun reset() {
        fieldChoice = null
        generation++
        ticking = false
        pages.forEach { it.comparison?.cancel() }
    }

    fun gesture(
        i: Int,
        action: ComparisonAction,
        x: Double = 0.5,
        y: Double = 0.5,
        dx: Short = 0,
        dy: Short = 0,
    ) = submit(i) { input.gesture(i, action, x, y, dx, dy) }

    fun beginSwipe(i: Int, x: Double, y: Double, toX: Double, toY: Double, horizontal: Boolean) =
        submit(i) { input.beginSwipe(i, x, y, toX, toY, horizontal) }

    private inline fun submit(i: Int, action: () -> ComparisonBatch) {
        if (
            closed ||
                confirming ||
                inspection != null ||
                i != leader ||
                fieldChoice != null ||
                reason != null ||
                !ready ||
                outputs.any { it == null }
        )
            return
        pulse()
        apply(action())
    }

    private fun pulse() {
        until = time() + 1100
        ticking = true
    }

    suspend fun runClock() {
        while (ticking && !closed) {
            delay(40)
            tick()
        }
    }

    fun tick() {
        if (closed || reason != null || !ticking) return
        if (time() >= until) ticking = false
        apply(input.tick())
    }

    private fun apply(batch: ComparisonBatch) {
        val epoch = generation
        leader = batch.leader
        mismatchPoint = batch.mismatchPoint
        if (batch.reason != ComparisonPause.PAUSED) used = null
        if (batch.reason == null) historyNote = null
        if (batch.reason != null) {
            reset()
            reason = batch.reason
            problem = batch.problem
            outputs.forEach { it?.cancel() }
            return
        }
        reason = null
        problem = null
        for (step in batch.steps) {
            if (closed || epoch != generation || reason != null) return
            val i = step.pane
            when (step.action) {
                ComparisonAction.CANCEL -> outputs[i]?.cancel()
                ComparisonAction.INSPECT -> {
                    val ok =
                        channel(i).inspect(requireNotNull(step.question)) { answer ->
                            if (!closed && epoch == generation && reason == null && ready) {
                                pulse()
                                apply(input.answer(i, answer))
                            }
                        }
                    if (!ok) interrupt(i)
                }
                else -> if (!ready || outputs[i]?.deliver(step) != true) interrupt(i)
            }
        }
    }

    fun requestRestart() {
        if (closed || confirming || inspection != null) return
        interrupt(leader)
        confirming = true
        restarting = true
        resetError = false
    }

    fun requestClose(): Boolean {
        if (fieldChoice != null) {
            fieldChoice = null
            return false
        }
        if (inspection != null) {
            stopInspection()
            return false
        }
        if (confirming) {
            leaving = null
            returning = null
            confirming = false
            restarting = false
            return false
        }
        if (pages.none { it.edited || it.localResult }) return true
        interrupt(leader)
        confirming = true
        return false
    }

    fun hide() {
        if (closed) return
        if (leaving != null || returning != null) requestClose()
        interrupt(leader)
        pages.forEach { it.lifecycle(false, false) }
    }

    fun close() {
        if (closed) return
        closed = true
        stopInspection()
        reset()
        outputs.forEach { it?.cancel() }
        outputs.fill(null)
        pages.forEach { it.destroy() }
        input.close()
        pages.map { requireNotNull(it.sites) }.distinct().forEach(retire)
    }
}
