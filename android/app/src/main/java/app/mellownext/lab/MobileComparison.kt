package app.mellownext.lab

import android.os.SystemClock
import android.view.KeyEvent
import androidx.compose.runtime.*
import app.mellownext.core.*
import kotlinx.coroutines.delay
import org.json.JSONObject

internal interface ComparisonOutput {
    val hasKeyFocus: Boolean
        get() = false

    fun takeKeyFocus() = Unit

    /**
     * Both engines ask for focus on every touch. A tap that is repeated in this pane would take the
     * on-screen keyboard away from the one the user types in.
     */
    fun mayTakeFocus(allowed: Boolean) = Unit

    fun region(window: android.view.Window): android.graphics.Rect? = null

    val pressing: Boolean
        get() = false

    fun deliver(step: ComparisonStep): Boolean

    /** Send a hardware key to the page as it came in. */
    fun type(event: KeyEvent): Boolean = false

    fun cancel()
}

/**
 * Two engines on the same page. They use the site data of the Space, like its tabs do, but have no
 * Session, no destination in the sidebar and no writer.
 */
internal class MobileComparison(
    val row: Row,
    lead: Engine,
    private val sites: MobileSites,
    private val retire: (MobileSites) -> Unit = {},
    private val time: () -> Long = SystemClock::uptimeMillis,
    private val filter: () -> PageFilter = { PageFilter() },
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

    /** Where each pane stands next to the one that leads. Only useful while linked. */
    var standings by mutableStateOf(List(2) { ComparisonStanding.WAITING })
        private set

    /** What the other pane does. Nothing but the user turns on mirroring. */
    var mode by mutableStateOf(ComparisonMode.FOLLOW)
        private set

    val mirrors
        get() = reason == null && mode == ComparisonMode.MIRROR

    /** Why the other pane gets no more clicks and keys. */
    var leftOut by mutableStateOf<ComparisonPause?>(null)
        private set

    /** The user has read what mirroring does, in this comparison. */
    private var agreed = false
    var askingToMirror by mutableStateOf(false)
        private set

    /** What was typed stayed in the leading pane. */
    var keptPrivate by mutableStateOf(false)
        private set

    /** A page asked for something that a comparison doesn't offer. */
    class Refusal(val pane: Int)

    var refusal by mutableStateOf<Refusal?>(null)
        private set

    var restarting by mutableStateOf(false)
        private set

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

    /** Back found no earlier page in this pane, but the other one has some. */
    class HistoryNote(val pane: Int)

    var historyNote by mutableStateOf<HistoryNote?>(null)
        private set

    // A key waits for the answer of each pane. Rust only sees its number.
    private val keys = LinkedHashMap<UInt, KeyEvent>()
    private var ticket = 0u

    private val apart = BooleanArray(2) { true }
    private val realign = LongArray(2)
    private val sent = BooleanArray(2)

    /** Did not get the starting address, which may work only once. No engine runs here yet. */
    private val waiting = mutableStateListOf(false, false)

    fun unopened(i: Int) = waiting[i]

    val engines = listOf(Engine.Chromium, Engine.Gecko)
    private val currentPages = mutableStateListOf(page(0), page(1))
    val pages: List<MobileTab>
        get() = currentPages

    private fun page(i: Int, address: String = row.url) =
        MobileTab(
                row.copy(url = address),
                engines[i],
                { _, _ -> },
                { _, _ -> },
                sites,
                comparison = ComparisonChannel(Events(i)),
                filter = filter(),
            )
            .apply { mute(true) }

    /** The starting address may work only once. Then it is for the leading pane. */
    private fun opens(i: Int) = i == leader || comparisonOpens(row.url)

    private fun hold(i: Int) {
        apply(input.hold(i))
    }

    init {
        for (i in 0..1) if (!opens(i)) {
            waiting[i] = true
            hold(i)
        }
    }

    private inner class Events(private val i: Int) : ComparisonEvents {
        private fun tell(batch: () -> ComparisonBatch) {
            if (closed) return
            stopInspection()
            pulse()
            apply(batch())
        }

        override fun changed() = tell { input.usable(i, usable(i)) }

        override fun refused() {
            if (!closed) refusal = Refusal(i)
        }

        override fun address(url: String, get: Boolean, sameDocument: Boolean) {
            if (closed) return
            if (!sameDocument) {
                apart[i] = true
                realign[i] = 0
                fieldChoice = null
                // The gesture belongs to the page that went away.
                if (!separate) outputs[i]?.cancel()
                if (i == leader && reason == null) apply(input.invalidate(i, true))
            }
            tell { input.address(i, url, get, sameDocument) }
        }

        override fun proven() = tell { input.proven(i) }

        override fun loading(running: Boolean) = tell { input.loading(i, running) }

        override fun followedLink() = !closed && (separate || input.followedLink(i))
    }

    fun canRetry(stopped: MobileTab): Boolean =
        !closed &&
            !confirming &&
            inspection == null &&
            pages.any { it === stopped } &&
            stopped.alive &&
            stopped.failure != null &&
            (stopped.comparison?.closed == true || (stopped.driver == null && !stopped.hasCommit))

    /**
     * Open a new view for a renderer that stopped. It joins at the address of the leading pane, or at
     * the start when that page came from a form.
     */
    fun retry(stopped: MobileTab): Boolean {
        if (!canRetry(stopped)) return false
        val i = pages.indexOf(stopped)
        val address = input.joining()?.takeIf { i != leader && !separate }
        val wait = address == null && !opens(i)
        replace(i, address ?: row.url, wait)
        apply(input.reopen(i))
        if (wait) hold(i)
        return true
    }

    private fun replace(i: Int, address: String, wait: Boolean = false) {
        outputs[i]?.let { detach(i, it) }
        pages[i].destroy()
        sent[i] = false
        apart[i] = true
        waiting[i] = wait
        currentPages[i] = page(i, address)
    }

    private fun channel(pane: Int) = requireNotNull(pages[pane].comparison)

    /** Shows its page and can take input, even if it is still loading the rest. */
    fun usable(i: Int): Boolean {
        val page = pages.getOrNull(i) ?: return false
        return !closed &&
            page.alive &&
            page.failure == null &&
            page.hasCommit &&
            page.comparison?.ready == true
    }

    /** Both engines show the same address. */
    val ready
        get() = pages.indices.all(::usable) && pages.first().url == pages.last().url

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
        get() =
            idle &&
                !separate &&
                fieldChoice == null &&
                pages.none { it.edited || it.loading || it.localResult }

    val canChooseField
        get() = idle && mirrors && inspection == null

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
            placeFocus()
        }
    }

    /** Only the leading pane has input focus, unless the panes are used separately. */
    private fun placeFocus() {
        outputs[leader]?.mayTakeFocus(true)
        val other = outputs[1 - leader] ?: return
        if (!separate && other.hasKeyFocus) outputs[leader]?.takeKeyFocus()
        other.mayTakeFocus(separate)
    }

    fun detach(i: Int, output: ComparisonOutput) {
        if (outputs[i] !== output) return
        relayout(i)
        output.cancel()
        outputs[i] = null
    }

    /** A view changed size. An answer about its old layout can't move a finger in the new one. */
    fun relayout(i: Int) {
        stopInspection()
        if (closed) return
        fieldChoice = null
        channel(i).layoutChanged()
        channel(i).cancel()
        if (i == leader && !separate) outputs[i]?.cancel()
        if (reason != null) return
        pulse()
        apply(input.invalidate(i, true))
    }

    /** Drop the gesture under way. The panes stay linked. */
    fun abandon(i: Int) {
        if (closed || reason != null) return
        channel(i).cancel()
        outputs[i]?.cancel()
        apply(input.invalidate(i, true))
    }

    /** Only follow from now on. Links the panes again if they were used separately. */
    fun follow() = choose(ComparisonMode.FOLLOW)

    /** Asks the first time. Choosing it again takes back a pane that was left out. */
    fun mirror() {
        if (agreed) choose(ComparisonMode.MIRROR)
        else if (canChooseMode) {
            outputs.forEach { it?.cancel() }
            confirming = true
            askingToMirror = true
        }
    }

    fun confirmMirror() {
        if (!askingToMirror) return
        askingToMirror = false
        confirming = false
        agreed = true
        choose(ComparisonMode.MIRROR)
    }

    val canChooseMode
        get() = !closed && !confirming && inspection == null && (reason == null || usable(leader))

    private fun choose(next: ComparisonMode) {
        if (!canChooseMode) return
        if (reason != null) link(leader)
        if (reason != null) return
        fieldChoice = null
        pulse()
        apply(input.setMode(next))
    }

    fun useSeparately() {
        if (closed || inspection != null) return
        reset()
        apply(input.pause())
    }

    fun use(i: Int) {
        if (!closed && separate && i in pages.indices) used = i
    }

    class Departure(val panes: List<Int>, val forward: Boolean, val revisions: List<Long>)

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
                pages.indices.all { i ->
                    val page = pages[i]
                    waiting[i] ||
                        page.alive &&
                            !page.loading &&
                            page.failure == null &&
                            page.driver != null &&
                            page.comparison?.closed == false
                }

    private fun revisions() = pages.indices.map { channel(it).revision }

    fun requestReturn() {
        if (!canReturn) return
        returning = ReturnStep(revisions())
        confirming = true
    }

    // Keep the live engines. Only the original GET belongs to both panes.
    fun confirmReturn(step: ReturnStep) {
        if (returning !== step) return
        returning = null
        confirming = false
        if (!canReturn || revisions() != step.revisions) return
        useSeparately()
        historyNote = null
        used = null
        // Gecko's start signal arrives asynchronously. Block linking now,
        // including a second tap before the next frame.
        val (open, held) = pages.indices.partition(::opens)
        open.forEach { pages[it].loading = true }
        open.forEach { pages[it].driver?.go(row.url) }
        held.forEach(::hold)
    }

    fun canTravel(i: Int, forward: Boolean): Boolean {
        val page = pages.getOrNull(i) ?: return false
        return !closed &&
            page.alive &&
            page.driver != null &&
            page.comparison?.closed != true &&
            if (forward) page.forward else page.back
    }

    // Each engine walks its own history. The panes take a step together while
    // linked, and the address that follows decides if they still match.
    fun travel(i: Int, forward: Boolean): Boolean {
        if (confirming || inspection != null || !canTravel(i, forward)) return false
        if (reason != null && !separate) useSeparately()
        val panes = if (separate) listOf(i) else pages.indices.filter { canTravel(it, forward) }
        if (separate) used = i
        historyNote = null
        val step = Departure(panes, forward, revisions())
        if (panes.any { pages[it].edited || pages[it].localResult }) {
            confirming = true
            leaving = step
        } else move(step)
        return true
    }

    private fun move(step: Departure) {
        input.travelled()
        step.panes.forEach { pages[it].travel(step.forward) }
    }

    fun confirmTravel(step: Departure) {
        if (leaving !== step) return
        leaving = null
        confirming = false
        if (step.panes.all { canTravel(it, step.forward) } && revisions() == step.revisions)
            move(step)
    }

    /** False leaves Back to the caller: an open overlay, or no pane has an earlier page. */
    fun back(): Boolean {
        if (closed || fieldChoice != null || inspection != null || confirming) return false
        val i = recent
        if (travel(i, false)) return true
        // Closing here would also discard the history of the other pane.
        if (!separate || pages.indices.none { it != i && canTravel(it, false) }) return false
        historyNote = HistoryNote(i)
        return true
    }

    /** Never load a page that came from a form again. That could send the form twice. */
    fun reload() {
        if (closed || confirming || inspection != null) return
        if (outputs.any { it?.pressing == true }) return
        pages.indices
            .filter { !separate || it == recent }
            .map { pages[it] }
            .filter { it.driver != null && it.hasCommit && !it.localResult && it.failure == null }
            .forEach { it.driver?.reload() }
    }

    fun forget(note: HistoryNote) {
        if (historyNote === note) historyNote = null
    }

    fun forget(note: Refusal) {
        if (refusal === note) refusal = null
    }

    fun canLead(i: Int) =
        i in pages.indices &&
            i != leader &&
            usable(i) &&
            reason == null &&
            !confirming &&
            inspection == null

    fun chooseLeader(i: Int) {
        if (!canLead(i) || outputs.any { it?.pressing == true } || input.leading()) return
        link(i)
    }

    fun link(i: Int) {
        if (!usable(i) || confirming || inspection != null) return
        val wasSeparate = separate
        reset()
        // The panes can have scrolled apart.
        for (pane in pages.indices) realign[pane] = if (pane == i) 0 else time()
        pulse()
        apply(input.resume(i))
        if (wasSeparate) outputs.forEach { it?.cancel() }
    }

    private fun reset() {
        fieldChoice = null
        generation++
        ticking = false
        keys.clear()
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

    /** A key from a hardware keyboard, for every pane that has the same field. */
    fun key(i: Int, event: KeyEvent) =
        submit(i) {
            val enter =
                event.keyCode == KeyEvent.KEYCODE_ENTER ||
                    event.keyCode == KeyEvent.KEYCODE_NUMPAD_ENTER
            ticket++
            keys[ticket] = KeyEvent(event)
            while (keys.size > MAX_KEYS) keys.remove(keys.keys.first())
            val down = event.action == KeyEvent.ACTION_DOWN
            val presses = enter || event.keyCode == KeyEvent.KEYCODE_SPACE
            val paste =
                event.keyCode == KeyEvent.KEYCODE_PASTE ||
                    event.keyCode == KeyEvent.KEYCODE_V && event.isCtrlPressed
            val letter = event.unicodeChar != 0 && !event.isCtrlPressed
            val text = down && !enter && (paste || letter)
            val moves = event.hasNoModifiers() && event.keyCode in MOVING
            input.typed(i, ComparisonKey(ticket, enter && down, presses, down, text, moves))
        }

    /** The on-screen keyboard talks to the leading page by itself. */
    fun typedOnScreen() {
        if (!closed) input.acted()
    }

    private inline fun submit(i: Int, action: () -> ComparisonBatch) {
        if (
            confirming ||
                inspection != null ||
                i != leader ||
                fieldChoice != null ||
                reason != null ||
                !usable(i) ||
                outputs[i] == null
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
        for (pane in pages.indices) {
            val at = realign[pane]
            if (at == 0L || time() < at) continue
            realign[pane] = 0
            if (pane != leader && usable(pane) && pages[pane].url == pages[leader].url)
                apply(input.realign(pane))
        }
        apply(input.tick())
        // A pane can still owe a click that waits for its cookie dialog.
        if (time() >= until && input.resting() && realign.all { it == 0L }) ticking = false
    }

    private fun apply(batch: ComparisonBatch) {
        val epoch = generation
        leader = batch.leader
        mismatchPoint = batch.mismatchPoint
        standings = batch.standings
        mode = batch.mode
        leftOut = batch.leftOut
        keptPrivate = batch.keptPrivate
        if (batch.reason != ComparisonPause.PAUSED) used = null
        if (batch.reason == null) historyNote = null
        if (batch.reason != null) {
            reset()
            reason = batch.reason
            problem = batch.problem
            placeFocus()
            outputs.forEach { it?.cancel() }
            return
        }
        reason = null
        problem = null
        placeFocus()
        for (i in pages.indices) {
            val now = usable(i)
            if (sent[i] != now) {
                sent[i] = now
                pulse()
                apply(input.usable(i, now))
                if (epoch != generation || reason != null) return
            }
        }
        for (i in pages.indices) {
            if (i == leader) apart[i] = false
            else if (
                apart[i] && sent[i] && sent[leader] && pages[i].url == pages[leader].url
            ) {
                // Give the new page a moment to settle before it scrolls along.
                apart[i] = false
                realign[i] = time() + 350
                pulse()
            }
        }
        for (visit in batch.visits) {
            val page = pages[visit.pane]
            if (waiting[visit.pane]) {
                replace(visit.pane, visit.url)
                continue
            }
            if (visit.pane != leader && page.alive && page.comparison?.closed == false)
                page.driver?.go(visit.url)
        }
        for (step in batch.steps) {
            if (closed || epoch != generation || reason != null) return
            perform(step, epoch)
        }
    }

    private fun perform(step: ComparisonStep, epoch: Long) {
        val i = step.pane
        // Meant for a page that has since gone, or is about to go.
        if (step.answer != 0u && !channel(i).holds(step.answer)) {
            outputs[i]?.cancel()
            apply(input.dropped(i, step.answer))
            return
        }
        when (step.action) {
            ComparisonAction.CANCEL -> outputs[i]?.cancel()
            ComparisonAction.INSPECT -> {
                val question = requireNotNull(step.question)
                val asked =
                    channel(i).inspect(question) { answer ->
                        if (!closed && epoch == generation && reason == null) {
                            pulse()
                            apply(input.answer(i, answer))
                        }
                    }
                // The page went away. Its next document gets a new question.
                if (!asked) {
                    val id = JSONObject(question).getLong("id")
                    apply(input.answer(i, """{"id":$id,"result":{"Err":"Page"}}"""))
                }
            }
            ComparisonAction.TYPE -> keys[step.ticket]?.let { outputs[i]?.type(it) }
            else ->
                if (outputs[i]?.deliver(step) != true) {
                    if (i == leader) abandon(i) else outputs[i]?.cancel()
                }
        }
    }

    fun requestRestart() {
        if (closed || confirming || inspection != null) return
        outputs.forEach { it?.cancel() }
        confirming = true
        restarting = true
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
            askingToMirror = false
            leaving = null
            returning = null
            confirming = false
            restarting = false
            return false
        }
        if (pages.none { it.edited || it.localResult }) return true
        outputs.forEach { it?.cancel() }
        confirming = true
        return false
    }

    fun hide() {
        if (closed) return
        if (leaving != null || returning != null || askingToMirror) requestClose()
        stopInspection()
        fieldChoice = null
        if (reason == null) abandon(leader)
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
        retire(sites)
    }

    private companion object {
        const val MAX_KEYS = 256

        /** Tab, Escape, Space and everything that scrolls or moves a cursor. */
        val MOVING =
            setOf(
                KeyEvent.KEYCODE_TAB,
                KeyEvent.KEYCODE_ESCAPE,
                KeyEvent.KEYCODE_SPACE,
                KeyEvent.KEYCODE_PAGE_UP,
                KeyEvent.KEYCODE_PAGE_DOWN,
                KeyEvent.KEYCODE_MOVE_HOME,
                KeyEvent.KEYCODE_MOVE_END,
                KeyEvent.KEYCODE_DPAD_LEFT,
                KeyEvent.KEYCODE_DPAD_UP,
                KeyEvent.KEYCODE_DPAD_RIGHT,
                KeyEvent.KEYCODE_DPAD_DOWN,
            )
    }
}
