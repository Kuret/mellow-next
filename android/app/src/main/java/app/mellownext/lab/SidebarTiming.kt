package app.mellownext.lab

import android.view.View
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay

@Composable
internal fun SidebarTimingMenu(state: BrowserState) {
    val core = state.core
    val current by
        produceState(remember(core) { core.sidebarCheck() }, core) {
            while (true) {
                value = core.sidebarCheck()
                delay(1000)
            }
        }
    val check = current
    if (check == null) {
        Note("This check needs a live connection to a relay that supports it.")
        return
    }
    if (check.result.isNotEmpty()) Note(check.result)
    Note(check.detail)
    Option(R.drawable.ic_cloud_sync, check.action) {
        state.watchSidebar(!check.active)
        state.dismiss()
    }
    if (check.hasReadings) {
        val context = LocalContext.current
        Option(R.drawable.ic_copy, "Copy timing report") {
            val report = core.sidebarReport()
            if (report != null) {
                context.copySensitive(report)
            } else {
                state.message = "This sync check has ended."
            }
            state.dismiss()
        }
    }
}

private fun BrowserState.canReportSidebar(): Boolean =
    checkingSidebar &&
        foreground &&
        !side.locked &&
        (docked || revealing) &&
        sheet == null &&
        !reviewing &&
        !choosingLink &&
        !confirmingDeviceStop &&
        comparing == null &&
        fullscreen == null &&
        !paneDrag.engaged &&
        media.request == null &&
        current?.links?.current == null &&
        current?.questions?.current == null &&
        current?.uploads?.current == null &&
        downloads.active == null &&
        message == null

// A composed or premeasured label is not evidence that the revision drew.
// Wait until the animation step following drawContent and reject clipped or
// detached labels, including those still moving on or off the screen.
private class DrawReport(
    private val view: View,
    private val eligible: () -> Boolean,
    private val send: () -> Unit,
) : Runnable {
    var position: LayoutCoordinates? = null
    private var queued = false

    private fun visible(): Boolean {
        val coords = position?.takeIf { it.isAttached } ?: return false
        if (
            !eligible() ||
                !view.isShown ||
                !view.hasWindowFocus() ||
                view.windowVisibility != View.VISIBLE
        )
            return false
        var ancestor: View? = view
        while (ancestor != null) {
            if (ancestor.alpha != 1f) return false
            ancestor = ancestor.parent as? View
        }
        val rect = coords.boundsInWindow()
        return rect.width > 0 &&
            rect.height > 0 &&
            rect.width + 1 >= coords.size.width &&
            rect.height + 1 >= coords.size.height
    }

    fun drawn() {
        if (!queued && visible()) {
            queued = true
            view.postOnAnimation(this)
        }
    }

    override fun run() {
        if (visible()) send() else queued = false
    }

    fun detach() {
        position = null
        view.removeCallbacks(this)
    }
}

@Composable
internal fun SidebarTimingMark(state: BrowserState, settled: Boolean) {
    val revision = state.side.sequence
    var tick by remember(state) { mutableIntStateOf(0) }
    LaunchedEffect(state) {
        while (state.checkingSidebar) {
            if (state.core.sidebarCheck()?.active != true) {
                state.watchSidebar(false)
                break
            }
            delay(1000)
            tick++
        }
    }
    val mark =
        remember(state, revision, state.side.pending, tick) { state.core.sidebarMark(revision) }
            ?: return
    val ticket = mark.ticket
    val view = LocalView.current
    val activity = LocalActivity.current as? BrowserActivity
    fun eligible() =
        activity?.showsSidebar(state) == true &&
            state.canReportSidebar() &&
            state.side.sequence == revision
    val report =
        if (ticket != null && settled && LocalWindowInfo.current.isWindowFocused && eligible()) {
            // The Android view may regain opacity without invalidating the
            // Compose layer. Retry only while the core still offers a ticket.
            val event =
                remember(state, ticket, revision, view, activity, tick) {
                    DrawReport(view, ::eligible) { state.core.sidebarDrawn(revision, ticket) }
                }
            DisposableEffect(event) { onDispose { event.detach() } }
            Modifier.onGloballyPositioned { event.position = it }
                .drawWithContent {
                    drawContent()
                    event.drawn()
                }
        } else Modifier
    val p = LocalShades.current
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = 48.dp)
            .clickable(role = Role.Button) { state.show(Card.SidebarTiming) }
            .then(report)
            .padding(horizontal = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Glyph(R.drawable.ic_cloud_sync, size = 17.dp, color = p.accent)
        Text(mark.label, color = p.sub, fontSize = 13.sp)
    }
}
