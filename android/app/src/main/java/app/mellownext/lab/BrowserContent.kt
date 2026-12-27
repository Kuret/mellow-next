package app.mellownext.lab

import android.content.Context
import android.os.Build
import android.view.View
import android.view.ViewStructure
import androidx.activity.ComponentActivity
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.platform.AbstractComposeView
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties

internal fun View.excludeForms() {
    importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
    if (Build.VERSION.SDK_INT >= 30) {
        importantForContentCapture = View.IMPORTANT_FOR_CONTENT_CAPTURE_NO_EXCLUDE_DESCENDANTS
    }
}

// Compose exposes text fields as virtual children. Importance alone is a hint:
// an explicit system Autofill request can still visit a private window.
private class BrowserContent(
    context: Context,
    private val content: @Composable () -> Unit,
) : AbstractComposeView(context) {
    init {
        excludeForms()
    }

    override fun dispatchProvideAutofillStructure(structure: ViewStructure, flags: Int) = Unit

    @Composable override fun Content() = content()
}

internal fun ComponentActivity.setBrowserContent(content: @Composable () -> Unit) {
    setContentView(BrowserContent(this, content))
}

// A Compose dialog has its own window, outside the activity's protected root.
@Composable
internal fun PrivateDialog(
    onDismissRequest: () -> Unit,
    properties: DialogProperties,
    content: @Composable () -> Unit,
) {
    Dialog(onDismissRequest, properties) {
        val current by rememberUpdatedState(content)
        AndroidView(factory = { context -> BrowserContent(context) { current() } })
    }
}
