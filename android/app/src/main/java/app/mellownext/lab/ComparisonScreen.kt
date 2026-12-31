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
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import app.mellownext.core.ComparisonPause
import kotlinx.coroutines.delay

private fun MobileComparison.notice() =
    when (reason) {
        ComparisonPause.PAGE ->
            if (ready) "The addresses match again. You can link input."
            else "The engines opened different pages or one page didn’t load."
        ComparisonPause.FOCUS -> "The engines focused different controls."
        ComparisonPause.LAYOUT -> "The layout changed during an action."
        ComparisonPause.CONTROL -> "The controls at that point don’t match."
        ComparisonPause.SENSITIVE -> "Use each pane separately for typing and sensitive controls."
        ComparisonPause.PROMPT -> "A site requested a dialog, file or new window."
        ComparisonPause.TIMEOUT -> "An engine didn’t respond to the page check."
        ComparisonPause.INTERRUPTED -> "Input stopped. Link again when both pages are ready."
        else -> null
    }

private fun MobileComparison.historyText(note: MobileComparison.HistoryNote): String {
    val engine = engines[note.pane]
    if (!note.moved) return "$engine can’t go back. Use the Back arrow in the other pane."
    val way = if (note.forward) "forward" else "back"
    return "Only $engine went $way. Link again when both pages show the same address."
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
    val ready = pair.ready
    val waiting = pair.pages.any { it.loading && it.failure == null }
    val notice = pair.notice()
    val stores = remember(pair) { actions.comparisonStores() }
    BackHandler { if (!pair.back()) state.leaveComparison() }
    LaunchedEffect(pair, working, pair.ticking) {
        if (working && pair.ticking) pair.runClock()
    }
    val channelsReady = pair.pages.all { it.comparison?.ready == true }
    LaunchedEffect(pair, working, waiting, ready, channelsReady) {
        if (working && !waiting && !ready) {
            delay(if (channelsReady) 540 else 3000)
            pair.checkAddresses()
        }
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
                        pair.separate &&
                            !ready &&
                            pair.canReturn &&
                            pair.pages.any { it.localResult } -> "Can’t link this page"
                        pair.separate &&
                            !ready &&
                            pair.canReturn &&
                            pair.pages[0].url != pair.pages[1].url -> "Different addresses"
                        pair.separate -> "Independent"
                        notice != null -> "Input paused"
                        ready -> "Linked input"
                        else -> "Checking pages…"
                    }
                BoxWithConstraints(Modifier.weight(1f)) {
                    val needed = if (pair.reason != null && !pair.separate) 554.dp else 425.dp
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
                            if (pair.reason == null)
                                DropdownMenuItem(
                                    text = { Text("Insert “Café 42”") },
                                    enabled = pair.canChooseField,
                                    onClick = {
                                        choosing = false
                                        pair.toggleField()
                                    },
                                )
                            if (pair.reason != null)
                                DropdownMenuItem(
                                    text = { Text("Link") },
                                    enabled = ready,
                                    onClick = {
                                        choosing = false
                                        pair.link(pair.leader)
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
                            if (pair.reason == null)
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
                            if (pair.reason != null)
                                TextButton(onClick = { pair.link(pair.leader) }, enabled = ready) {
                                    Text("Link", fontSize = 13.sp)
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
                if (stores != null)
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
                        if (stores == null) null
                        else { page -> state.retryComparisonPage(pair, page, stores) },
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
                        if (stores == null) null
                        else { page -> state.retryComparisonPage(pair, page, stores) },
                        Modifier.weight(1f).fillMaxWidth(),
                    )
                }
            // Inserting status text above the panes changes both viewports.
            // Keep retry guidance with the button inside the stopped pane.
            val retrying = stores != null && pair.pages.any(pair::canRetry)
            if (notice != null && pair.mismatchPoint == null && !retrying) BrowserNotice(notice)
            else if (notice == null)
                pair.historyNote?.let { note ->
                    LaunchedEffect(note) {
                        delay(4100)
                        pair.forget(note)
                    }
                    BrowserNotice(pair.historyText(note)) { pair.forget(note) }
                }
        }
    }
    pair.inspection?.let { request ->
        if (working && pair.canInspect) key(request) { ComparisonInspection(pair, request) }
        else SideEffect { if (pair.inspection === request) pair.stopInspection() }
    }
    val leaving = pair.leaving
    val returning = pair.returning
    if (returning != null)
        AlertDialog(
            onDismissRequest = { state.leaveComparison() },
            title = { Text("Return to the starting page?") },
            text = {
                Text(
                    "Each pane will reopen the starting address and keep its own cookies. You may lose unsaved edits. Input stays separate until you link it again."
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
            title = { Text("Leave the ${pair.engines[leaving.pane]} page?") },
            text = { Text("You may lose edits in this pane. The other page will stay open.") },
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
                        pair.resetError -> "Couldn’t open fresh comparison profiles."
                        pair.restarting ->
                            "Both engines will reopen the starting address in fresh profiles. This discards unsaved edits in both test pages."
                        else ->
                            "Closing both test pages discards unsaved edits. This won’t close your original tab."
                    }
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        if (pair.restarting && stores != null) state.restartComparison(pair, stores)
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
    retry: ((MobileTab) -> Unit)?,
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
            Column(Modifier.weight(1f)) {
                Text(
                    when {
                        marker == null -> page.host
                        lead -> "Marked action"
                        else -> "No matching control"
                    },
                    modifier =
                        if (marker == null) Modifier
                        else Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    color = if (marker == null) p.quiet else if (lead) p.ink else p.error,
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
                        if (retry != null && pair.canRetry(page)) {
                            Text(
                                "Retry opens the starting address in a fresh profile. Input stays separate.",
                                Modifier.padding(top = 6.dp).semantics {
                                    liveRegion = LiveRegionMode.Polite
                                },
                                fontSize = 13.sp,
                                lineHeight = 17.sp,
                                color = p.ink,
                                textAlign = TextAlign.Center,
                            )
                            TextButton(enabled = working, onClick = { retry(page) }) {
                                Text("Retry ${page.engine}")
                            }
                        }
                    }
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
                                    working && !pair.confirming && (lead || pair.separate),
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
