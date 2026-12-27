package app.mellownext.lab

import android.content.Context
import android.net.Uri
import org.mozilla.geckoview.GeckoResult
import org.mozilla.geckoview.GeckoSession
import org.mozilla.geckoview.GeckoSession.PromptDelegate
import org.mozilla.geckoview.GeckoSession.PromptDelegate.*

// nsGlobalWindowOuter supplies the principal's exposed prePath in
// ScriptDlgHeading. The pinned GeckoView API has no separate origin field
// for these three kinds of prompt. Never match fragments of a heading.
internal class GeckoHeadings(context: Context) {
    private val templates =
        context.assets.open("gecko-site-prompts.txt").bufferedReader().use { it.readLines() }

    fun matches(title: String?, origin: String): Boolean {
        return !title.isNullOrEmpty() &&
            title.length <= 1024 &&
            templates.any { it.replace("%S", origin) == title }
    }
}

internal class GeckoQuestions(
    private val page: MobileTab,
    private val headings: GeckoHeadings,
    private val context: Context,
    private val valid: (GeckoSession) -> Boolean,
) : PromptDelegate {

    private fun offer(
        session: GeckoSession,
        prompt: BasePrompt,
        kind: QuestionKind,
        message: String?,
        initial: String? = null,
        accept: (String) -> PromptResponse,
    ): GeckoResult<PromptResponse>? {
        if (!valid(session) || prompt.isComplete) return null
        val response = GeckoResult<PromptResponse>()
        val question =
            page.questions.offer(
                kind,
                page.url,
                message,
                initial,
                { headings.matches(prompt.title, it) },
            ) { answer ->
                prompt.setDelegate(null)
                if (!prompt.isComplete) {
                    response.complete(
                        if (answer != null && valid(session)) accept(answer) else prompt.dismiss()
                    )
                }
            } ?: return null
        prompt.setDelegate(
            object : PromptInstanceDelegate {
                override fun onPromptDismiss(prompt: BasePrompt) {
                    page.questions.answer(question, null)
                }
            }
        )
        return response
    }

    override fun onFilePrompt(
        session: GeckoSession,
        prompt: FilePrompt,
    ): GeckoResult<PromptResponse>? {
        if (!valid(session) || prompt.isComplete || prompt.capture != FilePrompt.Capture.NONE)
            return null
        val multiple =
            when (prompt.type) {
                FilePrompt.Type.SINGLE -> false
                FilePrompt.Type.MULTIPLE -> true
                else -> return null
            }
        val response = GeckoResult<PromptResponse>()
        val request =
            page.uploads.offer(multiple) { copies ->
                prompt.setDelegate(null)
                if (!prompt.isComplete) {
                    val result =
                        if (copies != null && valid(session)) {
                            prompt.confirm(context, copies.map(Uri::fromFile).toTypedArray())
                        } else prompt.dismiss()
                    response.complete(result)
                }
            } ?: return null
        prompt.setDelegate(
            object : PromptInstanceDelegate {
                override fun onPromptDismiss(prompt: BasePrompt) {
                    page.uploads.cancel(request)
                }
            }
        )
        return response
    }

    override fun onAlertPrompt(session: GeckoSession, prompt: AlertPrompt) =
        offer(session, prompt, QuestionKind.Alert, prompt.message) { prompt.dismiss() }

    override fun onButtonPrompt(session: GeckoSession, prompt: ButtonPrompt) =
        offer(session, prompt, QuestionKind.Confirm, prompt.message) {
            prompt.confirm(ButtonPrompt.Type.POSITIVE)
        }

    override fun onTextPrompt(session: GeckoSession, prompt: TextPrompt) =
        offer(session, prompt, QuestionKind.Prompt, prompt.message, prompt.defaultValue) {
            prompt.confirm(it)
        }
}
