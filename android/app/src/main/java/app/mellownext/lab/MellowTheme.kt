package app.mellownext.lab

import androidx.annotation.DrawableRes
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.time.LocalDateTime
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.delay

@Immutable
internal data class MellowColors(
    val dark: Boolean,
    val top: Color,
    val bottom: Color,
    val accent: Color,
) {
    val ink = Color(if (dark) 0xfff1f2f7 else 0xff252737)
    val sub = Color(if (dark) 0xffc9ccd9 else 0xff505568)
    val quiet = Color(if (dark) 0xffaeb2c4 else 0xff5b6174)
    val panel = Color(if (dark) 0xff30333e else 0xfff9fafd)
    val field = Color(if (dark) 0x16ffffff else 0x75ffffff)
    val active = Color(if (dark) 0x25ffffff else 0xe7ffffff)
    val line = Color(if (dark) 0x19ffffff else 0x19222849)
    val edge = Color(if (dark) 0x1affffff else 0x92ffffff)
    val error = Color(if (dark) 0xffff9ca6 else 0xffb22e40)
    val wash
        get() = Brush.linearGradient(listOf(top, bottom))
}

internal val looks = listOf("System", "Mist", "Rose", "Dusk", "Graphite")

internal fun palette(choice: String, dark: Boolean) =
    when (choice) {
        "Mist" -> MellowColors(false, Color(0xffe4eaf3), Color(0xffdedff0), Color(0xff455b9a))
        "Rose" -> MellowColors(false, Color(0xfff2e5e3), Color(0xffe8e1eb), Color(0xff8c4973))
        "Dusk" -> MellowColors(true, Color(0xff282e40), Color(0xff353247), Color(0xffb7c5ff))
        "Graphite" -> MellowColors(true, Color(0xff252629), Color(0xff202124), Color(0xffb1caff))
        else ->
            if (dark) MellowColors(true, Color(0xff242832), Color(0xff272732), Color(0xffaabffc))
            else MellowColors(false, Color(0xffe9ecf3), Color(0xffe2e4ef), Color(0xff495995))
    }

internal val LocalShades = staticCompositionLocalOf { palette("System", false) }

@Composable
internal fun MellowTheme(appearance: String, content: @Composable () -> Unit) {
    val dark = isSystemInDarkTheme()
    val p = remember(appearance, dark) { palette(appearance, dark) }
    val colors =
        remember(p) {
            (if (p.dark) darkColorScheme() else lightColorScheme()).copy(
                primary = p.accent,
                onPrimary = if (p.dark) Color(0xff202339) else Color.White,
                surface = p.panel,
                onSurface = p.ink,
                onSurfaceVariant = p.sub,
                background = p.top,
                onBackground = p.ink,
                surfaceContainer = p.panel,
                surfaceContainerHigh = p.panel,
                surfaceContainerHighest = p.bottom,
                secondaryContainer = p.bottom,
                onSecondaryContainer = p.ink,
                outline = p.quiet,
                outlineVariant = p.line,
                error = p.error,
            )
        }
    CompositionLocalProvider(LocalShades provides p, LocalContentColor provides p.ink) {
        MaterialTheme(colorScheme = colors, content = content)
    }
}

@Composable
internal fun Glyph(
    @DrawableRes image: Int,
    label: String? = null,
    size: Dp = 20.dp,
    color: Color = LocalShades.current.sub,
) {
    Icon(painterResource(image), label, Modifier.size(size), tint = color)
}

@Composable
internal fun Tool(
    @DrawableRes image: Int,
    label: String,
    enabled: Boolean = true,
    color: Color = LocalShades.current.sub,
    size: Dp = 20.dp,
    click: () -> Unit,
) {
    IconButton(onClick = click, enabled = enabled) {
        Glyph(image, label, size, if (enabled) color else color.copy(alpha = 0.38f))
    }
}

@Composable
internal fun StartPage(
    artwork: Boolean,
    newTab: () -> Unit,
    customize: () -> Unit,
    docked: Boolean = false,
    covered: Boolean = false,
) {
    val p = LocalShades.current
    var clock by remember { mutableStateOf(LocalDateTime.now()) }
    LaunchedEffect(Unit) {
        while (true) {
            clock = LocalDateTime.now()
            delay((60 - clock.second) * 1000L - clock.nano / 1000000 + 45)
        }
    }
    val date = remember { DateTimeFormatter.ofPattern("EEEE, d MMMM") }
    val time = remember { DateTimeFormatter.ofPattern("HH:mm") }
    val color = if (artwork) Color.White else p.ink
    val backdrop = if (artwork) Color(0x83182442) else p.field
    BoxWithConstraints(
        Modifier.fillMaxSize().background(if (artwork) Color(0xff465784) else p.top)
    ) {
        val small = maxHeight < 440.dp
        if (artwork)
            Image(
                painterResource(R.drawable.stillwater),
                null,
                Modifier.fillMaxSize(),
                contentScale = ContentScale.Crop,
                alignment = androidx.compose.ui.BiasAlignment(0.18f, 0f),
            )
        Column(
            Modifier.align(Alignment.TopCenter)
                .padding(top = if (small) 20.dp else maxHeight * 0.205f)
                .padding(horizontal = 22.dp)
                .widthIn(max = 414.dp)
                .fillMaxWidth(),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Text(
                clock.format(time),
                fontSize = if (small) 46.sp else 66.sp,
                fontWeight = FontWeight.Light,
                letterSpacing = (-1.5).sp,
                color = color,
            )
            Text(clock.format(date), fontSize = 14.sp, color = color)
            if (docked || covered) return@Column
            Spacer(Modifier.height(if (small) 14.dp else 27.dp))
            val shape = RoundedCornerShape(16.dp)
            Row(
                Modifier.fillMaxWidth()
                    .heightIn(min = 54.dp)
                    .clip(shape)
                    .background(backdrop)
                    .border(1.dp, if (artwork) Color(0x48ffffff) else p.edge, shape)
                    .clickable(onClick = newTab)
                    .padding(horizontal = 18.dp, vertical = 10.dp),
                horizontalArrangement = Arrangement.spacedBy(12.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Glyph(R.drawable.ic_search, color = color)
                Text(
                    "Search or enter an address",
                    color = color,
                    fontSize = 15.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (covered) return@BoxWithConstraints
        Box(
            Modifier.align(Alignment.BottomEnd)
                .padding(10.dp)
                .background(backdrop.copy(alpha = .21f), RoundedCornerShape(18.dp))
        ) {
            Tool(R.drawable.ic_settings_2, "Customize", color = color, click = customize)
        }
    }
}
