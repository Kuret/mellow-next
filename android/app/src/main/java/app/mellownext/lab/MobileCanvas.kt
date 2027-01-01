package app.mellownext.lab

import android.content.Context
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.*
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.AbsoluteAlignment
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.IntRect
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.isEmpty
import app.mellownext.core.Layout
import kotlin.math.roundToInt
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeoutOrNull

/**
 * A WebView can move between containers as the Fold changes size. A Gecko session gets a new
 * TextureView. Neither change opens a URL.
 */
private class PageContainer(context: Context) : FrameLayout(context) {
    var selectPane: (Boolean) -> Unit = {}
    var attached: NativePage? = null

    fun connect(driver: NativePage) {
        val view = driver.attach(context)
        (view.parent as? ViewGroup)?.removeView(view)
        addView(view, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        attached = driver
    }

    fun release() {
        if (isEmpty()) return
        val child = getChildAt(0)
        removeView(child)
        attached?.release(child)
        attached = null
    }

    fun pending(hide: Boolean) {
        descendantFocusability = if (hide) FOCUS_BLOCK_DESCENDANTS else FOCUS_AFTER_DESCENDANTS
        importantForAccessibility =
            if (hide) View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
            else View.IMPORTANT_FOR_ACCESSIBILITY_AUTO
    }

    override fun onInterceptTouchEvent(event: MotionEvent): Boolean {
        if (event.actionMasked == MotionEvent.ACTION_DOWN) {
            selectPane(event.unobscured())
        }
        return false
    }
}

@Composable
private fun LiveSurface(state: BrowserState, id: String, page: MobileTab, actions: MobileActions) {
    val candidate = state.replacement === page
    val cover = LocalShades.current.panel.toArgb()
    val driver = page.driver
    if (driver == null) {
        LaunchedEffect(page) {
            try {
                if (page.alive) page.driver = actions.factory(page)
            } catch (_: Exception) {
                page.failure = "The rendering engine couldn’t start."
            } catch (_: LinkageError) {
                page.failure = "This rendering engine is unavailable."
            }
        }
        return
    }
    key(driver) {
        AndroidView(
            modifier =
                if (candidate) Modifier.fillMaxSize().alpha(0f).clearAndSetSemantics {}
                else Modifier.fillMaxSize(),
            factory = { context ->
                PageContainer(context).apply {
                    pending(candidate)
                    page.behind = candidate
                    page.cover = cover
                    selectPane = { clear ->
                        if (state.replacement !== page) {
                            page.localAction()
                            page.links.reset()
                            page.questions.userGesture()
                            page.uploads.userGesture()
                            if (clear) page.media?.gesture(page)
                            state.cancelSwitch()
                            state.focus(id)
                        }
                    }
                    try {
                        connect(driver)
                    } catch (_: Exception) {
                        page.failure = "This page couldn’t open."
                    } catch (_: LinkageError) {
                        page.failure = "This rendering engine is unavailable."
                    }
                }
            },
            update = {
                it.pending(candidate)
                // A queued AndroidView update can run while the old pane
                // is being unmounted to show a comparison.
                val showing =
                    state.foreground &&
                        state.comparing == null &&
                        !state.side.locked &&
                        !state.choosingLink
                val focused =
                    showing &&
                        !candidate &&
                        id == state.selected &&
                        state.sheet == null &&
                        !state.revealing &&
                        (state.downloads.active == null ||
                            state.downloads.active?.phase == SavePhase.Writing)
                page.lifecycle(showing, focused, candidate)
            },
            onRelease = { it.release() },
        )
    }
}

@Composable
private fun Pane(state: BrowserState, id: String, actions: MobileActions, modifier: Modifier) {
    val p = LocalShades.current
    val row = state.side.item(id)
    val page = state.tabs[id]
    if (state.fullscreen != null && id != state.selected) return
    val split = state.fullscreen == null && state.panes.size > 1
    val rounded = state.docked || split
    val shape = RoundedCornerShape(if (rounded) 13.dp else 0.dp)
    Box(modifier.splitRegion(state, id).clip(shape).background(p.panel)) {
        val open = page?.unfiltered
        if (open != null) UnfilteredView(open) { page.closeUnfiltered() }
        else if (page == null || page.failure != null) {
            if (state.replacement?.id == id) LaunchedEffect(id) { state.cancelSwitch() }
            Column(
                Modifier.align(Alignment.Center)
                    .verticalScroll(rememberScrollState())
                    .padding(18.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                SiteSymbol(page?.host ?: row?.host.orEmpty(), page, true)
                Text(
                    page?.failure ?: row?.title.orEmpty(),
                    color = p.ink,
                    textAlign = TextAlign.Center,
                    maxLines = 4,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    page?.host ?: row?.host.orEmpty(),
                    color = p.quiet,
                    fontSize = 13.sp,
                    textAlign = TextAlign.Center,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                val previous = if (page == null) state.previousPage(id) else null
                if (previous != null) {
                    Text(
                        "Sync found two different addresses for this tab.",
                        color = p.sub,
                        fontSize = 13.sp,
                        textAlign = TextAlign.Center,
                    )
                }
                TextButton(onClick = { state.reload(id) }) {
                    Text(if (page == null) "Open page" else "Try again")
                }
                if (page?.canOpenUnfiltered == true) {
                    var confirming by remember(page) { mutableStateOf(false) }
                    if (confirming)
                        Text(
                            "The page opens as a temporary page without ad, tracker or malware blocking. You aren’t signed in there and nothing is kept. Links, downloads, uploads and permission requests don’t work.",
                            Modifier.widthIn(max = 420.dp),
                            color = p.sub,
                            fontSize = 14.sp,
                            lineHeight = 20.sp,
                            textAlign = TextAlign.Center,
                        )
                    TextButton(
                        onClick = { if (confirming) page.openUnfiltered() else confirming = true }
                    ) {
                        Text(
                            if (confirming) "Open without blocking" else "Open without blocking…",
                            color = if (confirming) p.error else p.accent,
                        )
                    }
                }
                if (previous != null)
                    TextButton(onClick = { state.select(previous) }) {
                        Text("Return to previous page")
                    }
            }
        } else {
            val candidate = state.replacement?.takeIf { it.id == id }
            // Keep the live view interactive. The candidate must be attached
            // to a view in order to load, but stays behind the original.
            for (surface in listOfNotNull(candidate, page)) {
                key(surface) { LiveSurface(state, id, surface, actions) }
            }
            if (candidate != null) {
                LaunchedEffect(candidate) {
                    withTimeoutOrNull(30_000L) {
                        snapshotFlow { candidate.failure != null || candidate.canReplace }
                            .first { it }
                    }
                    state.settleSwitch(candidate)
                }
                Row(
                    Modifier.align(Alignment.TopCenter)
                        .padding(10.dp)
                        .background(p.panel, RoundedCornerShape(15.dp))
                        .border(1.dp, p.edge, RoundedCornerShape(15.dp))
                        .padding(start = 14.dp, end = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        "Opening in ${candidate.engine}…",
                        color = p.ink,
                        fontSize = 13.sp,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    TextButton(onClick = state::cancelSwitch) { Text("Cancel") }
                }
            } else if (page.loading) {
                LinearProgressIndicator(
                    progress = { page.progress.coerceIn(0, 100) / 100f },
                    modifier = Modifier.fillMaxWidth().height(2.dp).align(Alignment.TopCenter),
                    color = p.accent,
                    trackColor = p.line,
                )
            }
        }
        // The surface stays below. The page before this one may still be there.
        val stopped = page?.filter?.stopped
        if (stopped != null && page.failure == null) StoppedPage(state, page, stopped)
        if (split && state.selected == id)
            Box(Modifier.matchParentSize().border(2.dp, p.accent, shape))
        SplitGuide(state, id)
    }
}

@Composable
internal fun StoppedPage(state: BrowserState, page: MobileTab, url: String) {
    val p = LocalShades.current
    var confirming by remember(url) { mutableStateOf(false) }
    Box(
        Modifier.fillMaxSize()
            .background(p.panel)
            .clickable(remember { MutableInteractionSource() }, indication = null) {
                state.focus(page.id)
            },
        contentAlignment = Alignment.Center,
    ) {
        Column(
            Modifier.widthIn(max = 420.dp).verticalScroll(rememberScrollState()).padding(22.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Glyph(R.drawable.ic_triangle_alert, size = 30.dp, color = p.error)
            Text(
                STOPPED_TITLE,
                Modifier.semantics {
                    heading()
                    liveRegion = LiveRegionMode.Polite
                },
                color = p.ink,
                fontSize = 19.sp,
                fontWeight = FontWeight.SemiBold,
                textAlign = TextAlign.Center,
            )
            Text(
                url,
                color = p.quiet,
                fontSize = 13.sp,
                textAlign = TextAlign.Center,
                maxLines = 3,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                if (confirming)
                    "This page may steal what you type or harm this device. Open it only if you are sure this warning is wrong."
                else STOPPED_WHY,
                color = p.sub,
                fontSize = 15.sp,
                lineHeight = 21.sp,
                textAlign = TextAlign.Center,
            )
            if (confirming) {
                Button(onClick = { confirming = false }) { Text("Cancel") }
                TextButton(onClick = { page.filter.openStopped?.invoke() }) {
                    Text("Open anyway", color = p.error)
                }
            } else {
                Button(
                    onClick = {
                        page.filter.stopped = null
                        if (!page.hasCommit) state.home()
                    }
                ) {
                    Text(if (page.hasCommit) "Back to the page" else "Close")
                }
                TextButton(onClick = { confirming = true }) { Text("Open anyway…") }
            }
        }
    }
}

@Composable
private fun Pages(
    state: BrowserState,
    actions: MobileActions,
    ids: List<String>,
    layout: Layout?,
) {
    val p = LocalShades.current
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val shape = layout?.takeIf { state.fullscreen == null }?.shape(ids)
        // A moved divider stays where it was released until the saved layout arrives.
        var shown by remember(layout?.gridId, layout?.revision, shape) { mutableStateOf(shape) }
        val density = LocalDensity.current
        val gap = with(density) { 8.dp.roundToPx() }
        val corner = Modifier.align(AbsoluteAlignment.TopLeft)
        val frame = SplitFrame(constraints.maxWidth, constraints.maxHeight, gap)
        // Keep the selected AndroidView in the same keyed group while the
        // Fold changes size or a synced divider moves. Releasing it tells
        // the engine the page is hidden and dismisses full-screen video.
        for (id in ids) {
            key(id) {
                val area = shown?.panes?.get(id)
                Pane(
                    state,
                    id,
                    actions,
                    if (area == null) Modifier.fillMaxSize()
                    else corner.place(frame.bounds(area), density),
                )
            }
        }
        if (layout == null) return@BoxWithConstraints
        val space = state.side.spaceId
        for (seam in shown?.seams.orEmpty()) {
            key(seam.id) {
                val grip = frame.grip(seam)
                val (reach, length) = with(density) { 16.dp.roundToPx() to 39.dp.roundToPx() }
                val center = grip.center
                val handle =
                    if (seam.vertical) {
                        val half = minOf(length, grip.width / 2)
                        IntRect(
                            center.x - half,
                            center.y - reach,
                            center.x + half,
                            center.y + reach,
                        )
                    } else {
                        val half = minOf(length, grip.height / 2)
                        IntRect(
                            center.x - reach,
                            center.y - half,
                            center.x + reach,
                            center.y + half,
                        )
                    }
                Box(
                    corner.place(handle, density)
                        .semantics { contentDescription = "Resize split" }
                        .draggable(
                            state =
                                rememberDraggableState { delta ->
                                    val current = shown ?: return@rememberDraggableState
                                    val now =
                                        current.seams.firstOrNull { it.id == seam.id }
                                            ?: return@rememberDraggableState
                                    val share = now.share + delta / frame.length(now)
                                    shown = current.moved(seam.id, share)
                                },
                            orientation =
                                if (seam.vertical) Orientation.Vertical else Orientation.Horizontal,
                            onDragStopped = {
                                val share = shown?.seams?.firstOrNull { it.id == seam.id }?.share
                                val percent = ((share ?: seam.share) * 100).roundToInt().toUByte()
                                val saved = layout.dividers.first { it.id == seam.id }
                                if (percent != saved.firstPercent)
                                    state.resizeDivider(
                                        space,
                                        layout.gridId,
                                        layout.revision,
                                        seam.id,
                                        percent,
                                        seam.vertical,
                                    )
                            },
                        ),
                    contentAlignment = Alignment.Center,
                ) {
                    Box(
                        (if (seam.vertical) Modifier.width(42.dp).height(4.dp)
                            else Modifier.width(4.dp).height(42.dp))
                            .background(p.quiet.copy(alpha = .68f), RoundedCornerShape(4.dp))
                    )
                }
            }
        }
    }
}

/** Counts from the top left in every language, like the shared layout. */
private fun Modifier.place(box: IntRect, density: Density) =
    with(density) {
        absoluteOffset { box.topLeft }.size(box.width.toDp(), box.height.toDp())
    }

@Composable
internal fun MobileCanvas(state: BrowserState, actions: MobileActions, modifier: Modifier) {
    val p = LocalShades.current
    val layout = state.layout
    val visible = state.panes
    val rounded = RoundedCornerShape(if (state.docked) 15.dp else 0.dp)
    Box(modifier.clip(rounded)) {
        when {
            state.selected.isEmpty() ->
                StartPage(
                    state.prefs.wallpaper,
                    { state.show(Card.New) },
                    { state.show(Card.Appearance) },
                    docked = state.docked,
                    covered = !state.docked && state.revealing,
                )
            else -> Pages(state, actions, visible, layout)
        }
        if (state.fullscreen == null && layout != null && layout.panes.size > visible.size) {
            val all = layout.panes.map { it.tab }
            val index = all.indexOf(state.selected)
            val shape = RoundedCornerShape(15.dp)
            Box(
                Modifier.align(
                        if (state.prefs.rightSide) Alignment.BottomStart else Alignment.BottomEnd
                    )
                    .padding(9.dp)
                    .clip(shape)
                    .background(p.panel.copy(alpha = .96f))
                    .border(1.dp, p.edge, shape)
                    .clickable(role = Role.Button, onClickLabel = "Next pane") {
                        state.select(all[(index + 1).mod(all.size)])
                    }
                    .padding(horizontal = 13.dp, vertical = 12.dp)
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(7.dp),
                ) {
                    Glyph(R.drawable.ic_columns_2, size = 17.dp)
                    Text("${index+1}/${all.size}", color = p.ink, fontSize = 13.sp)
                }
            }
        }
    }
}
