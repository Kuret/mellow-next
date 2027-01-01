package app.mellownext.lab

import android.content.Context
import android.content.SharedPreferences
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.edit
import java.io.File

/**
 * Looks for uBlock Origin in the files of GeckoView, without starting it. Its rules go away with the
 * add-on, so the owner hears that before anything opens the profile.
 */
internal class FormerBlocker(private val files: File, private val settings: SharedPreferences) {
    constructor(
        context: Context
    ) : this(
        context.filesDir,
        context.getSharedPreferences("window", Context.MODE_PRIVATE),
    )

    var pending by
        mutableStateOf(!settings.getBoolean("formerBlockerNoted", false) && installed())
        private set

    private fun installed(): Boolean =
        File(files, "mozilla").listFiles().orEmpty().any {
            File(it, "extensions/$FORMER_BLOCKER.xpi").exists() ||
                File(it, "extensions/$FORMER_BLOCKER").exists()
        }

    fun accept() {
        settings.edit(commit = true) { putBoolean("formerBlockerNoted", true) }
        pending = false
    }
}

@Composable
internal fun FormerBlockerNote(quit: () -> Unit, accept: () -> Unit) {
    val p = LocalShades.current
    Box(
        Modifier.fillMaxSize().background(p.wash).safeDrawingPadding().padding(20.dp),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            Modifier.widthIn(max = 430.dp),
            color = p.panel,
            contentColor = p.ink,
            shape = RoundedCornerShape(22.dp),
            shadowElevation = 8.dp,
        ) {
            Column(
                Modifier.verticalScroll(rememberScrollState()).padding(22.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(
                    "Your uBlock Origin rules are not carried over",
                    Modifier.semantics { heading() },
                    fontSize = 20.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    "Mellow Next now uses one blocker for every engine. Continuing removes uBlock Origin from Gecko, with its settings and the rules you wrote under My filters. Your tabs and sign-ins stay.",
                    fontSize = 15.sp,
                    lineHeight = 21.sp,
                )
                Text(
                    "You can add your rules again in Settings, under Lists and rules, in My rules.",
                    fontSize = 15.sp,
                    lineHeight = 21.sp,
                )
                Row(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                ) {
                    TextButton(onClick = quit) { Text("Quit") }
                    Button(onClick = accept) { Text("Continue") }
                }
            }
        }
    }
}
