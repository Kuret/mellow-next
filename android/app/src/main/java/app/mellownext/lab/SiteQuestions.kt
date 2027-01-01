package app.mellownext.lab

import androidx.compose.runtime.*
import app.mellownext.core.DialogText
import app.mellownext.core.pageDialog
import app.mellownext.core.validPageReply

internal enum class QuestionKind {
    Alert,
    Confirm,
    Prompt,
}

// Never a data class. The message and the edited reply must not appear
// in diagnostic output, saved instance state or the synchronized model.
internal class SiteQuestion(
    val kind: QuestionKind,
    val text: DialogText,
    val document: String,
    val complete: (String?) -> Unit,
)

internal class SiteQuestions(private val page: MobileTab) {
    var current by mutableStateOf<SiteQuestion?>(null)
        private set

    private var budget = 3

    fun userGesture() {
        if (current == null) budget = 3
    }

    private fun eligible() =
        page.alive &&
            page.visible &&
            page.fullscreen == null &&
            page.links.current == null &&
            page.focused &&
            page.hasCommit &&
            !page.reviewingDevices &&
            page.uploads.current == null &&
            page.sites != null &&
            page.failure == null &&
            !page.recovered

    fun offer(
        kind: QuestionKind,
        source: String,
        message: String?,
        initial: String? = null,
        checkOrigin: (String) -> Boolean = { true },
        complete: (String?) -> Unit,
    ): SiteQuestion? {
        page.comparison?.refuse()
        if (page.comparison != null) return null
        if (
            !eligible() ||
                current != null ||
                budget <= 0 ||
                source.length > 8192 ||
                (message?.length ?: 0) > 8192 ||
                (initial?.length ?: 0) > 4096 ||
                (kind != QuestionKind.Prompt && !initial.isNullOrEmpty())
        )
            return null
        val text = pageDialog(page.url, source, message.orEmpty(), initial.orEmpty()) ?: return null
        if (!checkOrigin(text.origin)) return null
        budget--
        return SiteQuestion(kind, text, page.url, complete).also { current = it }
    }

    fun answer(question: SiteQuestion, value: String?): Boolean {
        if (current !== question) return false
        if (
            value != null &&
                (value.length > 4096 ||
                    !validPageReply(value) ||
                    (question.kind != QuestionKind.Prompt && value.isNotEmpty()))
        )
            return false
        val result = value?.takeIf { eligible() && question.document == page.url }
        current = null
        if (result == null) budget = 0
        question.complete(result)
        return true
    }

    fun cancel() {
        current?.let { answer(it, null) }
    }
}
