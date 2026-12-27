package app.mellownext.lab

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import app.mellownext.core.validPageReply
import kotlinx.coroutines.delay

@Composable
internal fun SiteQuestionDialog(prompts: SiteQuestions, question: SiteQuestion) {
    val p = LocalShades.current
    val details = question.text
    var reply by
        remember(question) {
            mutableStateOf(TextFieldValue(details.initial, TextRange(0, details.initial.length)))
        }
    var ready by remember(question) { mutableStateOf(false) }
    val valid = reply.text.length <= 4096 && validPageReply(reply.text)
    val dismiss: () -> Unit = { prompts.answer(question, null) }
    val accept: () -> Unit = { if (ready && valid) prompts.answer(question, reply.text) }
    LaunchedEffect(question) {
        delay(250)
        ready = true
        delay(90000)
        dismiss()
    }
    Dialog(
        onDismissRequest = dismiss,
        properties =
            DialogProperties(
                securePolicy = SecureFlagPolicy.SecureOn,
                usePlatformDefaultWidth = false,
            ),
    ) {
        Surface(
            modifier =
                Modifier.padding(16.dp).widthIn(max = 428.dp).fillMaxWidth().semantics {
                    paneTitle = "Website message"
                },
            shape = RoundedCornerShape(22.dp),
            color = p.panel,
            shadowElevation = 17.dp,
        ) {
            Column(
                Modifier.padding(18.dp).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        "Website message",
                        fontSize = 13.sp,
                        color = p.accent,
                        fontWeight = FontWeight.Medium,
                    )
                    Text(
                        details.origin,
                        modifier = Modifier.semantics { heading() },
                        fontSize = 15.sp,
                        color = p.ink,
                        fontWeight = FontWeight.SemiBold,
                    )
                }
                HorizontalDivider(color = p.line)
                Text(
                    details.message,
                    modifier =
                        Modifier.heightIn(max = 185.dp).verticalScroll(rememberScrollState()),
                    fontSize = 16.sp,
                    color = p.ink,
                )
                if (question.kind == QuestionKind.Prompt) {
                    val focus = remember { FocusRequester() }
                    LaunchedEffect(question) { focus.requestFocus() }
                    OutlinedTextField(
                        reply,
                        { reply = it },
                        Modifier.fillMaxWidth().focusRequester(focus),
                        singleLine = true,
                        isError = !valid,
                        label = { Text("Your reply") },
                        shape = RoundedCornerShape(12.dp),
                        colors =
                            OutlinedTextFieldDefaults.colors(
                                focusedBorderColor = p.accent,
                                unfocusedBorderColor = p.quiet,
                                focusedLabelColor = p.accent,
                                focusedTextColor = p.ink,
                                unfocusedTextColor = p.ink,
                                cursorColor = p.accent,
                            ),
                        keyboardOptions =
                            KeyboardOptions(autoCorrectEnabled = false, imeAction = ImeAction.Done),
                        keyboardActions = KeyboardActions(onDone = { accept() }),
                    )
                    if (!valid)
                        Text(
                            "Use one line of up to 4,096 bytes.",
                            fontSize = 13.sp,
                            color = p.error,
                        )
                }
                Row(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement =
                        Arrangement.spacedBy(10.dp, androidx.compose.ui.Alignment.End),
                ) {
                    if (question.kind != QuestionKind.Alert) {
                        TextButton(onClick = dismiss) { Text("Cancel", color = p.ink) }
                    }
                    Button(
                        onClick = accept,
                        enabled = ready && valid,
                        colors =
                            ButtonDefaults.buttonColors(
                                containerColor = p.accent,
                                contentColor = p.panel,
                            ),
                    ) {
                        Text("OK")
                    }
                }
            }
        }
    }
}
