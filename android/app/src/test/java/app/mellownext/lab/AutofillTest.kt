package app.mellownext.lab

import android.app.assist.AssistStructure
import android.view.View
import android.view.ViewGroup
import android.view.ViewStructure
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.material3.OutlinedTextField
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.window.DialogProperties
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.annotation.Config

// Use Android's real structure writer. The constructor is outside the public SDK.
internal fun captureForm(view: View, explicit: Boolean = true): AssistStructure.ViewNode {
    val tree = AssistStructure::class.java.getConstructor().newInstance()
    val node = AssistStructure.ViewNode::class.java.getConstructor().newInstance()
    val writer =
        Class.forName("android.app.assist.AssistStructure\$ViewNodeBuilder")
            .getDeclaredConstructor(
                AssistStructure::class.java,
                node.javaClass,
                Boolean::class.javaPrimitiveType,
            )
            .apply { isAccessible = true }
            .newInstance(tree, node, false) as ViewStructure
    view.dispatchProvideAutofillStructure(
        writer,
        if (explicit) View.AUTOFILL_FLAG_INCLUDE_NOT_IMPORTANT_VIEWS else 0,
    )
    return node
}

internal fun checkPrivateForm(view: View) {
    assertEquals(View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS, view.importantForAutofill)
    assertEquals(
        View.IMPORTANT_FOR_CONTENT_CAPTURE_NO_EXCLUDE_DESCENDANTS,
        view.importantForContentCapture,
    )
    assertEquals(0, captureForm(view).childCount)
}

@RunWith(BrowserTestRunner::class)
@Config(sdk = [35])
class AutofillTest {
    @get:Rule val compose = createEmptyComposeRule()

    @Test
    fun directRequestsCannotReadBrowserFieldsOrDialogFields() {
        val window = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            var dialog: View? = null
            window.get().setBrowserContent {
                OutlinedTextField("Private input", {})
                PrivateDialog({}, DialogProperties()) {
                    dialog = LocalView.current
                    OutlinedTextField("Device code", {})
                }
            }
            compose.onNodeWithText("Device code").assertIsDisplayed()
            compose.runOnIdle {
                val root = window.get().findViewById<ViewGroup>(android.R.id.content)
                checkPrivateForm(root.getChildAt(0))
                checkPrivateForm(requireNotNull(dialog).parent as View)
            }
        } finally {
            window.pause().stop().destroy()
        }
    }

    @Test
    fun controlViewDoesContributeItsTextFields() {
        val window = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            window.get().setContent { OutlinedTextField("Example", {}) }
            compose.onNodeWithText("Example").assertIsDisplayed()
            compose.runOnIdle {
                val root = window.get().findViewById<ViewGroup>(android.R.id.content)
                assertTrue(captureForm(root.getChildAt(0)).childCount > 0)
            }
        } finally {
            window.pause().stop().destroy()
        }
    }
}
