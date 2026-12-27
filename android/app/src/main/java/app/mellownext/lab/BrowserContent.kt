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
private abstract class BrowserContent(context: Context) : AbstractComposeView(context) {
    init {
        excludeForms()
    }

    open fun hasActiveForm() = false

    override fun getImportantForAutofill(): Int =
        if (hasActiveForm()) View.IMPORTANT_FOR_AUTOFILL_YES
        else View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS

    override fun dispatchProvideAutofillStructure(structure: ViewStructure, flags: Int) {
        if (hasActiveForm()) super.dispatchProvideAutofillStructure(structure, flags)
    }
}

internal fun ComponentActivity.setBrowserContent(
    activeForm: (() -> Boolean)? = null,
    content: @Composable () -> Unit,
) {
    setContentView(
        object : BrowserContent(this) {
            override fun hasActiveForm() = activeForm?.invoke() == true

            @Composable override fun Content() = content()
        }
    )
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
        AndroidView(
            factory = { context ->
                object : BrowserContent(context) {
                    @Composable override fun Content() = current()
                }
            }
        )
    }
}
