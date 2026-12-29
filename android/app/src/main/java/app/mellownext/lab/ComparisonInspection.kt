package app.mellownext.lab

import android.graphics.Bitmap
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.*
import androidx.compose.ui.input.key.*
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.*
import java.text.NumberFormat

// No image is kept by the session, a ViewModel or saved state. Back,
// resizing, a document change or leaving the Activity drops this scope.
@Composable
internal fun ComparisonInspection(pair: MobileComparison, request: FrameRequest) {
    val window = LocalActivity.current?.window
    var captured by remember { mutableStateOf<List<Bitmap>?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    DisposableEffect(pair, request) {
        onDispose { if (pair.inspection === request) pair.stopInspection() }
    }
    LaunchedEffect(window) {
        if (
            window == null ||
                window.attributes.flags and android.view.WindowManager.LayoutParams.FLAG_SECURE != 0
        ) {
            error =
                "This window blocks screen captures. Lock any open protected Spaces and try again."
            return@LaunchedEffect
        }
        // Allow the square, borderless page to appear before requesting the buffer.
        withFrameNanos {}
        withFrameNanos {}
        captured = capturePanes(window, { pair.regions(window, request) })
        if (captured == null)
            error = "Couldn’t capture both pages. Keep them visible and try again."
    }
    error?.let { message ->
        AlertDialog(
            onDismissRequest = pair::stopInspection,
            title = { Text("Compare pixels") },
            text = { Text(message) },
            confirmButton = {
                TextButton(onClick = pair::stopInspection) { Text("Back to pages") }
            },
        )
    }
    captured?.let { frames ->
        Dialog(
            onDismissRequest = pair::stopInspection,
            properties =
                DialogProperties(
                    usePlatformDefaultWidth = false,
                    decorFitsSystemWindows = false,
                    securePolicy = SecureFlagPolicy.SecureOn,
                ),
        ) {
            CapturedFrames(frames, request.leader, pair.engines, pair::stopInspection)
        }
    }
}

@Composable
internal fun CapturedFrames(
    frames: List<Bitmap>,
    reference: Int,
    engines: List<Engine>,
    done: () -> Unit,
) {
    val p = LocalShades.current
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    var showing by remember { mutableIntStateOf(-1) }
    var exact by remember { mutableStateOf(false) }
    var marks by remember(exact) { mutableStateOf<PixelMarks?>(null) }
    var failed by remember(exact) { mutableStateOf(false) }
    val numbers = remember { NumberFormat.getIntegerInstance() }
    LaunchedEffect(exact) {
        marks = compareFrames(frames[reference], frames[1 - reference], exact)
        failed = marks == null
    }
    val result = marks
    val current = if (showing < 0) result?.bitmap else frames[showing]
    val label = if (showing < 0) "Differences in orange" else "Captured ${engines[showing]} page"
    Column(
        Modifier.fillMaxSize()
            .background(p.wash)
            .safeDrawingPadding()
            .onPreviewKeyEvent {
                if (it.type != KeyEventType.KeyDown) false
                else
                    when {
                        it.key == Key.Escape -> {
                            done()
                            true
                        }
                        it.isCtrlPressed && it.key == Key.One -> {
                            showing = 0
                            true
                        }
                        it.isCtrlPressed && it.key == Key.Two -> {
                            showing = 1
                            true
                        }
                        it.isCtrlPressed && it.key == Key.D -> {
                            showing = -1
                            true
                        }
                        else -> false
                    }
            }
            .focusRequester(focus)
            .focusable()
    ) {
        Row(
            Modifier.fillMaxWidth().padding(start = 16.dp, end = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f).padding(vertical = 8.dp)) {
                Text(
                    "Compare pixels",
                    fontWeight = FontWeight.Medium,
                    color = p.ink,
                    fontSize = 17.sp,
                )
                Text(
                    when {
                        failed -> "These frames have different sizes."
                        result == null -> "Comparing frames…"
                        else ->
                            "${numbers.format(result.changed)} of ${numbers.format(result.compared)} pixels differ"
                    },
                    Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    color = p.sub,
                    fontSize = 13.sp,
                )
            }
            TextButton(onClick = done) { Text("Back to pages", fontSize = 13.sp) }
        }
        Row(
            Modifier.align(Alignment.CenterHorizontally)
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            for (i in -1..1) {
                FilterChip(
                    selected = showing == i,
                    onClick = { showing = i },
                    label = {
                        Text(if (i < 0) "Differences" else engines[i].name, fontSize = 13.sp)
                    },
                )
            }
        }
        if (current != null) {
            PixelImage(current, label, Modifier.weight(1f).fillMaxWidth())
        } else {
            Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                if (!failed) CircularProgressIndicator()
            }
        }
        Row(
            Modifier.fillMaxWidth()
                .heightIn(min = 52.dp)
                .toggleable(value = exact, role = Role.Checkbox, onValueChange = { exact = it })
                .padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterHorizontally),
        ) {
            Checkbox(checked = exact, onCheckedChange = null)
            Text("Include small changes", color = p.ink, fontSize = 14.sp)
        }
    }
}

// Hold the same position while switching between the two originals and the mask.
@Composable
private fun PixelImage(frame: Bitmap, label: String, modifier: Modifier) {
    var zoom by remember { mutableFloatStateOf(1f) }
    var offset by remember { mutableStateOf(Offset.Zero) }
    fun IntSize.move(at: Offset, pan: Offset, next: Float) {
        val fit = minOf(width.toFloat() / frame.width, height.toFloat() / frame.height)
        val pivot = at - Offset(width / 2f, height / 2f)
        val moved = pivot + (offset - pivot) * (next / zoom) + pan
        val dx = (frame.width * fit * next - width).coerceAtLeast(0f) / 2
        val dy = (frame.height * fit * next - height).coerceAtLeast(0f) / 2
        offset = Offset(moved.x.coerceIn(-dx, dx), moved.y.coerceIn(-dy, dy))
        zoom = next
    }
    Box(
        modifier
            .clipToBounds()
            .background(Color(0xff141519))
            .pointerInput(frame.width, frame.height) {
                detectTransformGestures { center, pan, scale, _ ->
                    size.move(center, pan, (zoom * scale).coerceIn(1f, 8f))
                }
            }
            .pointerInput(frame.width, frame.height) {
                detectTapGestures(
                    onDoubleTap = { at ->
                        size.move(at, Offset.Zero, if (zoom == 1f) 3f else 1f)
                    }
                )
            }
    ) {
        Image(
            frame.asImageBitmap(),
            label,
            Modifier.fillMaxSize().graphicsLayer {
                scaleX = zoom
                scaleY = zoom
                translationX = offset.x
                translationY = offset.y
            },
            contentScale = ContentScale.Fit,
            filterQuality = FilterQuality.None,
        )
    }
}
