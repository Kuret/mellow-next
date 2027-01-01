package app.mellownext.lab

import android.view.View
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import app.mellownext.core.ComparisonPause
import app.mellownext.core.ComparisonStanding
import kotlinx.coroutines.delay

private fun MobileComparison.notice(): String? {
    val lead = engines[leader]
    return when {
        separate ->
            historyNote?.let {
                "${engines[it.pane]} can’t go back. Use the Back arrow in the other pane."
            }
        reason == ComparisonPause.SENSITIVE ->
            "This could sign you in, pay or confirm something, so no pane got it. Choose Use separately and do it in each pane."
        reason != null -> "Input stopped. Choose Follow to continue."
        leftOut != null ->
            "${engines[1 - leader]} is left out. It ${leftOut.why()}. It gets no taps or keys until both panes open a new page, or until you choose Link again."
        standings[1 - leader] == ComparisonStanding.HELD && usable(leader) ->
            "${engines[1 - leader]} didn’t open this address, because it may work only once or do something by itself. It follows from the next page on."
        keptPrivate -> "This field is private. What you type stays in the $lead pane."
        refusal != null ->
            "${engines[refusal!!.pane]} asked for a file, a permission, a dialog or a new window. A comparison doesn’t offer those."
        else -> null
    }
}

/** Why a pane is left out, after its name. */
private fun ComparisonPause?.why() =
    when (this) {
        ComparisonPause.PAGE -> "was on another page"
        ComparisonPause.FOCUS -> "can’t repeat that key"
        ComparisonPause.SENSITIVE -> "doesn’t have what you typed in a private field"
        ComparisonPause.TIMEOUT -> "didn’t answer in time"
        ComparisonPause.DRAG -> "can’t tell where you dragged something"
        else -> "doesn’t show the same thing around that control"
    }

private const val MIRROR = "Mirror clicks and typing"

private fun MobileComparison.standing(pane: Int) =
    when {
        reason != null || pane == leader || pages[pane].failure != null -> null
        standings[pane] == ComparisonStanding.WAITING -> "Catching up"
        standings[pane] == ComparisonStanding.ELSEWHERE -> "Different page"
        standings[pane] == ComparisonStanding.HELD -> "Not opened"
        standings[pane] == ComparisonStanding.MISSED -> "No match"
        standings[pane] == ComparisonStanding.LEFT_OUT ->
            when (leftOut) {
                ComparisonPause.PAGE -> "Left out: other page"
                ComparisonPause.FOCUS -> "Left out: missed a key"
                ComparisonPause.SENSITIVE -> "Left out: private field"
                ComparisonPause.TIMEOUT -> "Left out: no answer"
                ComparisonPause.DRAG -> "Left out: missed a drag"
                else -> "Left out: no match"
            }
        else -> null
    }

@Composable
internal fun ComparisonScreen(
    state: BrowserState,
    actions: MobileActions,
    pair: MobileComparison,
    modifier: Modifier,
) {
    val p = LocalShades.current
    val working = state.foreground && !state.side.locked && !pair.closed
    val usable = pair.usable(pair.leader)
    val notice = pair.notice()
    BackHandler { if (!pair.back()) state.leaveComparison() }
    LaunchedEffect(pair, working, pair.ticking) {
        if (working && pair.ticking) pair.runClock()
    }
    Column(modifier.background(p.wash).padding(horizontal = 6.dp).padding(bottom = 6.dp)) {
        // Keep both panes the same size while the picker replaces the controls.
        val controls =
            Modifier.fillMaxWidth().height(maxOf(48.dp, 44.dp * LocalDensity.current.fontScale))
        if (pair.fieldChoice != null) {
            Row(controls, verticalAlignment = Alignment.CenterVertically) {
                Text(
                    "Tap an empty text field in the ${pair.engines[pair.leader]} pane.",
                    Modifier.weight(1f).padding(start = 9.dp).semantics {
                        liveRegion = LiveRegionMode.Polite
                    },
                    fontSize = 14.sp,
                    lineHeight = 18.sp,
                    color = p.ink,
                )
                TextButton(onClick = pair::toggleField) { Text("Cancel") }
            }
        } else
            Row(controls, verticalAlignment = Alignment.CenterVertically) {
                val status =
                    when {
                        pair.separate -> "Separate"
                        pair.reason != null -> "Paused"
                        usable && pair.mirrors -> "Mirroring"
                        usable -> "Following"
                        pair.pages[pair.leader].failure != null -> "Not loaded"
                        else -> "Loading…"
                    }
                BoxWithConstraints(Modifier.weight(1f)) {
                    val needed = if (pair.reason != null && !pair.separate) 640.dp else 530.dp
                    if (maxWidth < needed * LocalDensity.current.fontScale) {
                        var choosing by remember(pair, pair.reason) { mutableStateOf(false) }
                        Row(
                            Modifier.clickable(
                                    enabled = pair.inspection == null,
                                    role = Role.Button,
                                    onClickLabel = "Input options",
                                ) {
                                    choosing = true
                                }
                                .heightIn(min = 48.dp)
                                .padding(horizontal = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Text(
                                status,
                                Modifier.weight(1f, fill = false),
                                fontSize = 15.sp,
                                color = p.ink,
                                fontWeight = FontWeight.Medium,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Glyph(R.drawable.ic_chevron_down, size = 16.dp, color = p.sub)
                        }
                        DropdownMenu(expanded = choosing, onDismissRequest = { choosing = false }) {
                            if (pair.leftOut != null)
                                DropdownMenuItem(
                                    text = { Text("Link again") },
                                    onClick = {
                                        choosing = false
                                        pair.mirror()
                                    },
                                )
                            if (pair.mirrors)
                                DropdownMenuItem(
                                    text = { Text("Insert “Café 42”") },
                                    enabled = pair.canChooseField,
                                    onClick = {
                                        choosing = false
                                        pair.toggleField()
                                    },
                                )
                            if (pair.reason != null || pair.mirrors)
                                DropdownMenuItem(
                                    text = { Text("Follow") },
                                    enabled = pair.canChooseMode,
                                    onClick = {
                                        choosing = false
                                        pair.follow()
                                    },
                                )
                            if (!pair.mirrors)
                                DropdownMenuItem(
                                    text = { Text(MIRROR) },
                                    enabled = pair.canChooseMode,
                                    onClick = {
                                        choosing = false
                                        pair.mirror()
                                    },
                                )
                            if (!pair.separate)
                                DropdownMenuItem(
                                    text = { Text("Use separately") },
                                    onClick = {
                                        choosing = false
                                        pair.useSeparately()
                                    },
                                )
                            if (pair.reason != null)
                                DropdownMenuItem(
                                    text = { Text("Return to start") },
                                    enabled = working && pair.canReturn,
                                    onClick = {
                                        choosing = false
                                        pair.requestReturn()
                                    },
                                )
                        }
                    } else {
                        Row(
                            Modifier.fillMaxWidth().padding(start = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                status,
                                Modifier.weight(1f),
                                fontSize = 15.sp,
                                color = p.ink,
                                fontWeight = FontWeight.Medium,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                            if (pair.leftOut != null)
                                TextButton(onClick = pair::mirror) {
                                    Text("Link again", fontSize = 13.sp)
                                }
                            else if (pair.mirrors)
                                TextButton(
                                    onClick = pair::toggleField,
                                    enabled = pair.canChooseField,
                                ) {
                                    Text("Insert “Café 42”", fontSize = 13.sp)
                                }
                            if (!pair.separate)
                                TextButton(onClick = pair::useSeparately) {
                                    Text("Use separately", fontSize = 13.sp)
                                }
                            if (pair.reason != null || pair.mirrors)
                                TextButton(onClick = pair::follow, enabled = pair.canChooseMode) {
                                    Text("Follow", fontSize = 13.sp)
                                }
                            if (!pair.mirrors)
                                TextButton(onClick = pair::mirror, enabled = pair.canChooseMode) {
                                    Text(MIRROR, fontSize = 13.sp)
                                }
                            if (pair.reason != null)
                                TextButton(
                                    onClick = pair::requestReturn,
                                    enabled = working && pair.canReturn,
                                ) {
                                    Text("Return to start", fontSize = 13.sp)
                                }
                        }
                    }
                }
                if (!pair.separate)
                    Tool(
                        R.drawable.ic_layers,
                        "Compare pixels",
                        enabled = pair.canInspect && pair.inspection == null,
                        click = pair::inspect,
                    )
                Tool(R.drawable.ic_refresh_cw, "Restart both", click = pair::requestRestart)
                Tool(R.drawable.ic_x, "Close comparison") { state.leaveComparison() }
            }
        BoxWithConstraints(Modifier.fillMaxWidth().weight(1f)) {
            if (maxWidth > maxHeight || maxWidth >= 680.dp)
                Row(Modifier.fillMaxSize(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    for (i in pair.pages.indices) ComparisonPane(
                        pair,
                        i,
                        actions,
                        working,
                        { page -> state.retryComparisonPage(pair, page) },
                        Modifier.weight(1f).fillMaxHeight(),
                    )
                }
            else
                Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    for (i in pair.pages.indices) ComparisonPane(
                        pair,
                        i,
                        actions,
                        working,
                        { page -> state.retryComparisonPage(pair, page) },
                        Modifier.weight(1f).fillMaxWidth(),
                    )
                }
            // Inserting status text above the panes changes both viewports.
            val history = pair.historyNote
            val refusal = pair.refusal
            if (notice != null) {
                val forget = {
                    history?.let(pair::forget)
                    refusal?.let(pair::forget)
                    Unit
                }
                LaunchedEffect(history, refusal) {
                    delay(4100)
                    forget()
                }
                BrowserNotice(
                    notice,
                    onDismiss = forget.takeIf { history != null || refusal != null },
                )
            }
        }
    }
    pair.inspection?.let { request ->
        if (working && pair.canInspect) key(request) { ComparisonInspection(pair, request) }
        else SideEffect { if (pair.inspection === request) pair.stopInspection() }
    }
    val leaving = pair.leaving
    val returning = pair.returning
    if (pair.askingToMirror)
        AlertDialog(
            onDismissRequest = { state.leaveComparison() },
            title = { Text("$MIRROR?") },
            text = {
                Text(
                    "Both panes repeat your taps and typing, on the accounts you’re signed in to in that engine. Before each tap, Mellow checks that the panes show the same thing, and leaves a pane out when they differ. It can miss a difference, so there is no guarantee. Use this only where a wrong tap is harmless."
                )
            },
            confirmButton = {
                TextButton(enabled = working, onClick = pair::confirmMirror) { Text(MIRROR) }
            },
            dismissButton = {
                TextButton(onClick = { state.leaveComparison() }) { Text("Cancel") }
            },
        )
    else if (returning != null)
        AlertDialog(
            onDismissRequest = { state.leaveComparison() },
            title = { Text("Return to the starting page?") },
            text = {
                Text(
                    "Each pane will reopen the starting address. You may lose unsaved edits. Input stays separate until you link it again."
                )
            },
            confirmButton = {
                TextButton(enabled = working, onClick = { pair.confirmReturn(returning) }) {
                    Text("Return to start")
                }
            },
            dismissButton = {
                TextButton(onClick = { state.leaveComparison() }) { Text("Cancel") }
            },
        )
    else if (leaving != null)
        AlertDialog(
            onDismissRequest = { state.leaveComparison() },
            title = {
                Text(
                    leaving.panes.singleOrNull()?.let { "Leave the ${pair.engines[it]} page?" }
                        ?: "Leave both pages?"
                )
            },
            text = {
                Text(
                    if (leaving.panes.size > 1) "You may lose unsaved edits in both pages."
                    else "You may lose unsaved edits in this pane. The other page stays open."
                )
            },
            confirmButton = {
                TextButton(enabled = working, onClick = { pair.confirmTravel(leaving) }) {
                    Text(if (leaving.forward) "Go forward" else "Go back", color = p.error)
                }
            },
            dismissButton = {
                TextButton(onClick = { state.leaveComparison() }) { Text("Cancel") }
            },
        )
    else if (pair.confirming)
        AlertDialog(
            onDismissRequest = { state.leaveComparison() },
            title = {
                Text(
                    if (pair.restarting) "Restart the comparison?"
                    else "Discard comparison changes?"
                )
            },
            text = {
                Text(
                    when {
                        pair.restarting ->
                            "Both engines will reopen the starting address. You may lose unsaved edits. Cookies and sign-ins stay."
                        else ->
                            "Closing the comparison discards unsaved edits in both pages. Your original tab stays open."
                    }
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        if (pair.restarting) state.restartComparison(pair)
                        else state.leaveComparison(discard = true)
                    }
                ) {
                    Text(if (pair.restarting) "Restart" else "Discard", color = p.error)
                }
            },
            dismissButton = {
                TextButton(onClick = { state.leaveComparison() }) { Text("Cancel") }
            },
        )
}

@Composable
private fun ComparisonPane(
    pair: MobileComparison,
    i: Int,
    actions: MobileActions,
    working: Boolean,
    retry: (MobileTab) -> Unit,
    modifier: Modifier,
) {
    val p = LocalShades.current
    val page = pair.pages[i]
    val channel = requireNotNull(page.comparison)
    val measuring = working && channel.ready && page.activeOrigin != null
    LaunchedEffect(channel, measuring, channel.revision) {
        if (!measuring) return@LaunchedEffect
        // Let the new Android view settle before asking the document.
        delay(90)
        repeat(3) {
            channel.measure()
            delay(260)
            if (channel.viewport != null) return@LaunchedEffect
        }
    }
    val lead = pair.leader == i
    val driving = lead && pair.reason == null
    val version = remember(page) { page.engine.runtimeVersion() }
    val accent =
        when {
            pair.problem == i && !pair.separate -> p.error
            driving -> p.accent
            else -> p.sub
        }
    val inspecting = pair.inspection != null
    val marker = pair.mismatchPoint
    val standing = pair.standing(i)
    val shape = if (inspecting) RectangleShape else RoundedCornerShape(14.dp)
    val choose = pair.canLead(i)
    val back = pair.canTravel(i, false)
    val forward = pair.canTravel(i, true)
    Column(
        modifier
            .clip(shape)
            .background(p.panel)
            .border(
                1.dp,
                if (inspecting) Color.Transparent
                else if (driving) p.accent.copy(alpha = .65f) else p.edge,
                shape,
            )
    ) {
        Row(
            Modifier.fillMaxWidth()
                .heightIn(min = 48.dp)
                .semantics { selected = driving }
                .clickable(
                    enabled = choose,
                    role = Role.Button,
                    onClickLabel = "Lead with ${page.engine}",
                ) {
                    pair.chooseLeader(i)
                }
                .padding(start = 12.dp, end = if (back || forward) 0.dp else 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Glyph(
                if (driving) R.drawable.ic_link_2 else R.drawable.ic_code_xml,
                size = 17.dp,
                color = accent,
            )
            Column {
                Text(
                    page.engine.name,
                    fontSize = 14.sp,
                    lineHeight = 17.sp,
                    color = p.ink,
                    fontWeight = FontWeight.Medium,
                )
                if (!version.isNullOrEmpty())
                    Text(
                        version,
                        Modifier.widthIn(max = 111.dp),
                        fontSize = 11.sp,
                        lineHeight = 14.sp,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        color = p.quiet,
                    )
            }
            if (driving) Text("Lead", fontSize = 12.sp, color = accent)
            if (pair.mirrors && pair.standings[i] != ComparisonStanding.LEFT_OUT)
                Text("Mirror", fontSize = 12.sp, color = p.accent)
            Column(Modifier.weight(1f)) {
                Text(
                    when {
                        marker != null && lead -> "Marked action"
                        marker != null &&
                            pair.standings[i] == ComparisonStanding.WAITING &&
                            !pair.separate -> "No match yet"
                        else -> standing ?: page.host
                    },
                    modifier =
                        if (marker == null && standing == null) Modifier
                        else Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    color = if (marker == null && standing == null) p.quiet else p.ink,
                )
                if (measuring)
                    channel.viewport?.let { size ->
                        val label = "${size.width} × ${size.height}"
                        Text(
                            label,
                            modifier =
                                Modifier.clearAndSetSemantics {
                                    text =
                                        AnnotatedString(
                                            "Viewport ${size.width} by ${size.height} CSS pixels"
                                        )
                                },
                            fontSize = 11.sp,
                            lineHeight = 14.sp,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            color = p.sub,
                        )
                    }
            }
            // A pane without history keeps its plain header. The accent
            // marks the pane that the system Back gesture will move.
            if (back || forward)
                Row {
                    if (back)
                        Tool(
                            R.drawable.ic_arrow_left,
                            "Back in ${page.engine}",
                            working,
                            if (pair.recent == i) p.accent else p.sub,
                        ) {
                            pair.travel(i, false)
                        }
                    if (forward)
                        Tool(R.drawable.ic_arrow_right, "Forward in ${page.engine}", working) {
                            pair.travel(i, true)
                        }
                }
        }
        Box(
            Modifier.fillMaxWidth().weight(1f).pointerInput(pair, i) {
                // Watch only. The page still receives the whole gesture.
                awaitEachGesture {
                    awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                    pair.use(i)
                }
            },
            contentAlignment = Alignment.Center,
        ) {
            val driver = page.driver
            val failure = page.failure
            when {
                failure != null ->
                    Column(
                        Modifier.verticalScroll(rememberScrollState()).padding(10.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        Text(failure, fontSize = 14.sp, color = p.error)
                        if (pair.canRetry(page)) {
                            TextButton(enabled = working, onClick = { retry(page) }) {
                                Text("Retry ${page.engine}")
                            }
                        }
                    }
                pair.unopened(i) ->
                    Text(
                        "${page.engine} didn’t open this address.",
                        Modifier.padding(10.dp),
                        fontSize = 14.sp,
                        color = p.sub,
                    )
                driver == null ->
                    LaunchedEffect(page, working) {
                        if (!working || !page.alive) return@LaunchedEffect
                        try {
                            page.driver = actions.factory(page)
                        } catch (_: Exception) {
                            page.failure = "The rendering engine couldn’t start."
                            page.finished(false)
                        } catch (_: LinkageError) {
                            page.failure = "This rendering engine is unavailable."
                            page.finished(false)
                        }
                    }
                else ->
                    key(driver) {
                        AndroidView<View>(
                            modifier =
                                Modifier.fillMaxSize()
                                    .then(
                                        if (inspecting || (pair.reason != null && !pair.separate))
                                            Modifier.clearAndSetSemantics {}
                                        else Modifier
                                    ),
                            factory = { context ->
                                try {
                                    ComparisonView(context, pair, i, driver)
                                } catch (_: Exception) {
                                    page.failure = "This test page couldn’t open."
                                    View(context)
                                } catch (_: LinkageError) {
                                    page.failure = "This rendering engine is unavailable."
                                    View(context)
                                }
                            },
                            update = {
                                page.lifecycle(
                                    working,
                                    // GeckoView ignores keys in a page without focus, also
                                    // the ones that come along from the other pane.
                                    working &&
                                        !pair.confirming &&
                                        (lead || pair.separate || pair.reason == null),
                                )
                            },
                            onRelease = { (it as? ComparisonView)?.release() },
                        )
                    }
            }
            if (marker != null && lead && !inspecting && failure == null)
                Canvas(Modifier.matchParentSize()) {
                    val point =
                        Offset(size.width * marker.x.toFloat(), size.height * marker.y.toFloat())
                    val radius = 13.dp.toPx()
                    drawCircle(Color(0xff251d18), radius, point, style = Stroke(6.dp.toPx()))
                    drawCircle(Color(0xffffa242), radius, point, style = Stroke(4.dp.toPx()))
                }
            if (page.loading && failure == null)
                LinearProgressIndicator(
                    progress = { page.progress / 100f },
                    modifier = Modifier.fillMaxWidth().height(2.dp).align(Alignment.TopCenter),
                )
        }
    }
}
