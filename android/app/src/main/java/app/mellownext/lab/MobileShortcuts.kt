package app.mellownext.lab

import android.view.KeyEvent

internal fun BrowserState.shortcut(event: KeyEvent): Boolean {
    val state = this
    if (!state.imports.showing && event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) {
        if (event.isCtrlPressed && !event.isAltPressed) {
            when (event.keyCode) {
                KeyEvent.KEYCODE_T ->
                    if (event.isShiftPressed) state.restore() else state.show(Card.New)
                KeyEvent.KEYCODE_L,
                KeyEvent.KEYCODE_K -> state.show(if (state.row != null) Card.Address else Card.New)
                KeyEvent.KEYCODE_F -> state.show(Card.Find)
                KeyEvent.KEYCODE_H -> state.show(Card.History)
                KeyEvent.KEYCODE_W ->
                    if (state.sheet != null) state.dismiss() else state.closeTab(state.selected)
                KeyEvent.KEYCODE_N ->
                    state.show(
                        if (event.isShiftPressed) Card.NewSpace else Card.NewFolder,
                        state.side.spaceId,
                    )
                KeyEvent.KEYCODE_COMMA -> state.show(Card.Settings)
                KeyEvent.KEYCODE_R -> state.reload()
                KeyEvent.KEYCODE_M ->
                    return !event.isShiftPressed &&
                        state.sheet == null &&
                        state.toggleMute(state.selected)
                KeyEvent.KEYCODE_B ->
                    if (state.wide) state.preferences { it.copy(compact = !it.compact) }
                    else state.revealing = !state.revealing
                else -> return false
            }
            return true
        }
        if (event.keyCode == KeyEvent.KEYCODE_ESCAPE && (state.revealing || state.sheet != null))
            return state.back()
    }
    return false
}
