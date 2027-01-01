package app.mellownext.lab

import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.*
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.roundToInt
import kotlinx.coroutines.delay

private val slide = spring<Float>(dampingRatio = .92f, stiffness = 680f)

@Composable
internal fun Backdrop(alpha: Float, hide: () -> Unit) {
    Box(
        Modifier.fillMaxSize()
            .background(Color(0xff0f1422).copy(alpha = alpha))
            .clickable(
                interactionSource = remember { MutableInteractionSource() },
                indication = null,
                role = Role.Button,
                onClickLabel = "Dismiss",
                onClick = hide,
            )
    )
}

@Composable
private fun SlidingSidebar(state: BrowserState, modifier: Modifier) {
    val p = LocalShades.current
    val right = state.prefs.rightSide
    val sign = if (right) -1f else 1f
    val edge = if (right) Alignment.CenterEnd else Alignment.CenterStart
    val open = state.revealing
    val progress = remember { Animatable(if (open) 1f else 0f) }
    var dragging by remember { mutableStateOf(false) }
    var dragged by remember { mutableFloatStateOf(0f) }
    LaunchedEffect(open, dragging) {
        if (!dragging) progress.animateTo(if (open) 1f else 0f, slide)
    }
    val fraction = (if (dragging) dragged else progress.value).coerceIn(0f, 1f)
    BoxWithConstraints(modifier) {
        val width =
            (maxWidth * .85f).coerceIn(
                minOf(maxWidth - 20.dp, 268.dp),
                minOf(maxWidth - 20.dp, 368.dp),
            )
        val travel = with(LocalDensity.current) { (width + 12.dp).toPx() }
        if (fraction > 0f) {
            Backdrop(.32f * fraction) {
                state.selection.clear()
                state.revealing = false
            }
            val shape = RoundedCornerShape(22.dp)
            MobileSidebar(
                state,
                Modifier.align(edge)
                    .offset { IntOffset((-sign * (1f - fraction) * travel).roundToInt(), 0) }
                    .padding(7.dp)
                    .width(width)
                    .fillMaxHeight()
                    .shadow(14.dp, shape)
                    .clip(shape)
                    .border(1.dp, p.edge, shape)
                    .semantics { paneTitle = "Sidebar" },
                fullyOpen = open && !dragging && fraction == 1f,
            )
        }
        // Exclude just the thumb grip from system Back. The opposite edge,
        // and both edges when the sheet is open, still belong to Android.
        if (!open || dragging) {
            Box(
                Modifier.align(edge)
                    .width(20.dp)
                    .fillMaxHeight()
                    .draggable(
                        orientation = Orientation.Horizontal,
                        state =
                            rememberDraggableState { delta ->
                                dragged = (dragged + sign * delta / travel).coerceIn(0f, 1f)
                            },
                        onDragStarted = {
                            progress.stop()
                            dragged = progress.value
                            dragging = true
                        },
                        onDragStopped = { velocity ->
                            progress.snapTo(dragged)
                            state.revealing = dragged + sign * velocity * .12f / travel > .34f
                            dragging = false
                        },
                    ),
                contentAlignment = edge,
            ) {
                Box(
                    Modifier.fillMaxWidth()
                        .height(170.dp)
                        .systemGestureExclusion()
                        .semantics { contentDescription = "Show sidebar" }
                        .clickable(
                            role = Role.Button,
                            indication = null,
                            interactionSource = remember { MutableInteractionSource() },
                        ) {
                            state.revealing = true
                        },
                    contentAlignment = Alignment.Center,
                ) {
                    if (!dragging) {
                        Box(
                            Modifier.width(5.dp)
                                .height(54.dp)
                                .clip(RoundedCornerShape(5.dp))
                                .background(Color(0x7322283b))
                                .border(1.dp, Color(0x80ffffff), RoundedCornerShape(5.dp))
                        )
                    }
                }
            }
        }
    }
}

@Composable
internal fun MobileWindow(
    state: BrowserState,
    actions: MobileActions,
    modifier: Modifier = Modifier,
) {
    Box(modifier) {
        WindowContent(state, actions, Modifier.fillMaxSize())
        DeviceStatus(state, Modifier.align(Alignment.TopCenter).safeDrawingPadding())
    }
}

@Composable
private fun WindowContent(state: BrowserState, actions: MobileActions, modifier: Modifier) {
    val p = LocalShades.current
    val right = state.prefs.rightSide
    state.comparing?.let { pair ->
        key(pair) { ComparisonScreen(state, actions, pair, modifier) }
        return
    }
    val sheet = state.sheet
    val message = state.message
    BackHandler(
        enabled =
            state.selection.enabled ||
                state.revealing ||
                sheet != null ||
                state.selected.isNotBlank()
    ) {
        state.back()
    }
    LaunchedEffect(message, state.foreground) {
        if (message != null && state.foreground) {
            delay(4100)
            if (state.message == message) state.message = null
        }
    }
    BoxWithConstraints(modifier.background(p.wash)) {
        val dockWidth = if (maxWidth >= 920.dp) 280.dp else 264.dp
        val wide = maxWidth >= 648.dp
        // The keyboard takes space from maxHeight, but must not hide a pane.
        val window = LocalWindowInfo.current.containerSize
        val short = with(LocalDensity.current) { window.height.toDp() } < 480.dp
        SideEffect {
            state.wide = wide
            state.short = short
        }
        val fullscreen = state.fullscreen
        val docked = wide && !state.prefs.compact && fullscreen == null
        LaunchedEffect(docked) { if (docked) state.revealing = false }
        val links = state.current?.links
        val link = links?.current
        val prompts = state.current?.questions
        val question = prompts?.current
        val uploads = state.current?.uploads
        val request = uploads?.current
        val hidden =
            state.current?.reviewingDevices == true ||
                link != null ||
                question != null ||
                request != null ||
                sheet != null ||
                (!docked && state.revealing) ||
                state.downloads.active?.phase == SavePhase.Review
        val edge = if (right) Alignment.CenterEnd else Alignment.CenterStart
        val margin = if (docked) 8.dp else 0.dp
        Box(
            Modifier.fillMaxSize().then(if (hidden) Modifier.clearAndSetSemantics {} else Modifier)
        ) {
            MobileCanvas(
                state,
                actions,
                Modifier.fillMaxSize()
                    .padding(
                        start = if (docked && !right) dockWidth else margin,
                        end = if (docked && right) dockWidth else margin,
                        top = margin,
                        bottom = margin,
                    ),
            )
            if (docked) MobileSidebar(state, Modifier.width(dockWidth).fillMaxHeight().align(edge))
        }
        if (!docked && fullscreen == null) {
            SlidingSidebar(
                state,
                Modifier.fillMaxSize()
                    .alpha(if (state.paneDrag.engaged) 0f else 1f)
                    .then(if (sheet != null) Modifier.clearAndSetSemantics {} else Modifier),
            )
        }
        if (fullscreen != null) {
            key(fullscreen) {
                FullscreenSurface(fullscreen) { state.current?.exitFullscreen() }
            }
        }
        if (state.localCopy.showing) LocalCopyDialog(state)
        else if (sheet != null)
            key(sheet) {
                val entry = sheet.card in entryCards
                val find = sheet.card == Card.Find
                val roomy = entry || sheet.card == Card.Rules
                val shape = RoundedCornerShape(if (find) 17.dp else 22.dp)
                if (!find) Backdrop(if (state.revealing) .20f else .31f) { state.dismiss() }
                val position =
                    when {
                        find -> Alignment.TopCenter
                        wide -> if (entry) Alignment.TopCenter else Alignment.Center
                        else -> Alignment.BottomCenter
                    }
                val gap = if (wide && entry && !find) minOf(maxHeight * .12f, 100.dp) else 0.dp
                Surface(
                    Modifier.align(position)
                        .padding(horizontal = 10.dp, vertical = 10.dp)
                        .padding(top = gap)
                        .widthIn(max = if (roomy) 570.dp else 398.dp)
                        .fillMaxWidth()
                        .heightIn(max = if (entry) maxHeight * .82f else maxHeight * .92f)
                        .border(1.dp, p.edge, shape),
                    shape = shape,
                    shadowElevation = 17.dp,
                    color = p.panel,
                ) {
                    when {
                        state.imports.showing -> MobileImport(state, actions)
                        entry -> MobileFinder(state, sheet, actions)
                        else -> MobileMenu(state, sheet, actions)
                    }
                }
            }
        if (
            links != null && link != null && sheet == null && !state.side.locked && state.foreground
        ) {
            key(link) { LinkMenu(state, link) { links.dismiss(link) } }
        }
        if (!state.localCopy.showing && prompts != null && question != null) {
            key(question) { SiteQuestionDialog(prompts, question) }
        }
        if (!state.localCopy.showing && uploads != null && request != null) {
            key(request) { UploadPanel(state, uploads, request) }
        }
        state.downloads.active?.let { file -> key(file) { DownloadPanel(state, file) } }
        if (message != null && state.downloads.active == null) {
            // A Material Surface consumes taps even without an onClick.
            // Keep a status update clear of the active menu's actions.
            val above = sheet != null && sheet.card !in entryCards && sheet.card != Card.Find
            BrowserNotice(message, above)
        }
    }
}

@Composable
internal fun BoxScope.BrowserNotice(
    message: String,
    above: Boolean = false,
    onDismiss: (() -> Unit)? = null,
) {
    Box(
        Modifier.align(if (above) Alignment.TopCenter else Alignment.BottomCenter)
            .padding(20.dp)
            .widthIn(max = 430.dp)
            .shadow(7.dp, RoundedCornerShape(16.dp))
            .background(Color(0xff242735))
            .then(
                if (onDismiss == null) Modifier
                else Modifier.clickable(onClickLabel = "Dismiss", onClick = onDismiss)
            )
    ) {
        Text(
            message,
            Modifier.padding(horizontal = 17.dp, vertical = 12.dp).semantics {
                liveRegion = LiveRegionMode.Polite
            },
            fontSize = 14.sp,
            color = Color.White,
            textAlign = TextAlign.Center,
        )
    }
}
