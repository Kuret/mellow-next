package app.mellownext.lab

import android.view.KeyEvent
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputConnectionWrapper

// Mark the local document as edited without retaining or relaying any text.
internal fun InputConnection?.observeInput(page: MobileTab): InputConnection? {
    if (this == null) return null
    return object : InputConnectionWrapper(this, false) {
        override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
            page.userInput()
            return super.commitText(text, newCursorPosition)
        }

        override fun setComposingText(text: CharSequence?, newCursorPosition: Int): Boolean {
            page.userInput()
            return super.setComposingText(text, newCursorPosition)
        }

        override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
            page.userInput()
            return super.deleteSurroundingText(beforeLength, afterLength)
        }

        override fun performContextMenuAction(id: Int): Boolean {
            if (
                id == android.R.id.cut ||
                    id == android.R.id.paste ||
                    id == android.R.id.pasteAsPlainText
            )
                page.userInput()
            return super.performContextMenuAction(id)
        }

        override fun sendKeyEvent(event: KeyEvent): Boolean {
            event.observeInput(page)
            return super.sendKeyEvent(event)
        }
    }
}

internal fun KeyEvent.observeInput(page: MobileTab) {
    if (action == KeyEvent.ACTION_DOWN && repeatCount == 0) {
        page.uploads.userGesture()
        if (
            hasNoModifiers() &&
                (keyCode == KeyEvent.KEYCODE_ENTER || keyCode == KeyEvent.KEYCODE_SPACE)
        )
            page.media?.gesture(page)
    }
    if (
        action == KeyEvent.ACTION_DOWN &&
            (isPrintingKey ||
                keyCode == KeyEvent.KEYCODE_DEL ||
                keyCode == KeyEvent.KEYCODE_FORWARD_DEL)
    )
        page.userInput()
}
