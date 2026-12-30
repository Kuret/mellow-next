package app.mellownext.lab

import android.view.Window
import android.widget.FrameLayout
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import kotlinx.coroutines.delay

@Composable
internal fun ImmersiveVideo(window: Window) {
    DisposableEffect(window) {
        val bars = WindowCompat.getInsetsController(window, window.decorView)
        val restore = bars.systemBarsBehavior
        bars.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        bars.hide(WindowInsetsCompat.Type.systemBars())
        onDispose {
            bars.systemBarsBehavior = restore
            bars.show(WindowInsetsCompat.Type.systemBars())
        }
    }
}

@Composable
internal fun FullscreenSurface(video: Fullscreen, exit: () -> Unit) {
    Box(Modifier.fillMaxSize()) {
        // Gecko resizes the existing surface. WebView supplies a separate
        // native view whose lifetime ends with its CustomViewCallback.
        video.view?.let { surface ->
            AndroidView(
                modifier = Modifier.fillMaxSize().background(Color.Black),
                factory = { context ->
                    FrameLayout(context).apply {
                        excludeForms()
                        addView(
                            surface,
                            FrameLayout.LayoutParams(
                                FrameLayout.LayoutParams.MATCH_PARENT,
                                FrameLayout.LayoutParams.MATCH_PARENT,
                            ),
                        )
                    }
                },
                onRelease = { it.removeAllViews() },
                update = {},
            )
        }
        FullscreenHint(video.origin, exit)
    }
}

@Composable
internal fun BoxScope.FullscreenHint(origin: String, exit: () -> Unit) {
    var show by remember(origin) { mutableStateOf(true) }
    LaunchedEffect(origin) {
        delay(4000)
        show = false
    }
    if (show) {
        Row(
            Modifier.align(Alignment.TopCenter)
                .safeDrawingPadding()
                .padding(12.dp)
                .widthIn(max = 500.dp)
                .background(Color(0xff20232b), RoundedCornerShape(14.dp))
                .clickable(
                    role = Role.Button,
                    onClickLabel = "Exit full screen",
                    onClick = exit,
                )
                .padding(horizontal = 16.dp, vertical = 12.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                origin,
                Modifier.weight(1f, fill = false),
                color = Color.White,
                fontSize = 13.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text("Use Back to exit full screen", color = Color.White, fontSize = 13.sp)
        }
    }
}
