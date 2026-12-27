package app.mellownext.lab

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import app.mellownext.core.siteOrigin

@Composable
internal fun LinkMenu(state: BrowserState, link: SiteLink, dismiss: () -> Unit) {
    val context = LocalContext.current
    val p = LocalShades.current
    val origin = remember(link) { siteOrigin(link.url).orEmpty() }
    PrivateDialog(
        onDismissRequest = dismiss,
        properties =
            DialogProperties(
                securePolicy = SecureFlagPolicy.SecureOn,
                usePlatformDefaultWidth = false,
            ),
    ) {
        Surface(
            Modifier.safeDrawingPadding()
                .padding(12.dp)
                .widthIn(max = 398.dp)
                .fillMaxWidth()
                .semantics { paneTitle = "Link" },
            shape = RoundedCornerShape(22.dp),
            color = p.panel,
            shadowElevation = 17.dp,
        ) {
            Column(Modifier.verticalScroll(rememberScrollState()).padding(11.dp)) {
                Row(
                    Modifier.fillMaxWidth().padding(start = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Glyph(R.drawable.ic_link, color = p.accent)
                    Text(
                        "Link",
                        Modifier.weight(1f).padding(horizontal = 10.dp).semantics { heading() },
                        fontWeight = FontWeight.SemiBold,
                        fontSize = 17.sp,
                        color = p.ink,
                    )
                    Tool(R.drawable.ic_x, "Dismiss", size = 19.dp, click = dismiss)
                }
                Column(
                    Modifier.padding(4.dp)
                        .fillMaxWidth()
                        .background(p.field, RoundedCornerShape(12.dp))
                        .padding(12.dp)
                ) {
                    if (origin.isNotEmpty())
                        Text(
                            origin,
                            color = p.ink,
                            fontWeight = FontWeight.Medium,
                            fontSize = 14.sp,
                        )
                    val path = link.url.removePrefix(origin)
                    if (path.isNotEmpty() && path != "/")
                        Text(
                            path,
                            Modifier.heightIn(max = 100.dp).verticalScroll(rememberScrollState()),
                            color = p.sub,
                            fontSize = 13.sp,
                            lineHeight = 18.sp,
                        )
                }
                Option(R.drawable.ic_plus, "Open link in new tab") { state.follow(link) }
                Option(R.drawable.ic_layers, "Open in background") {
                    state.follow(link, background = true)
                }
                if (state.canUseChromium) {
                    for (engine in listOf(Engine.Chromium, Engine.Gecko)) {
                        Option(R.drawable.ic_globe, "Open link in " + engine.name) {
                            state.follow(link, engine)
                        }
                    }
                }
                Option(R.drawable.ic_link, "Copy link") {
                    state.takeLink(link)?.let { context.copySensitive(it) }
                }
            }
        }
    }
}
