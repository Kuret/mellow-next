package app.mellownext.lab

import android.view.KeyEvent

internal fun MobileComparison.historyShortcut(event: KeyEvent): Boolean {
    if (!event.hasModifiers(KeyEvent.META_ALT_ON)) return false
    val forward =
        when (event.keyCode) {
            KeyEvent.KEYCODE_DPAD_LEFT -> false
            KeyEvent.KEYCODE_DPAD_RIGHT -> true
            else -> return false
        }
    if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0 && fieldChoice == null)
        travel(recent, forward)
    return true
}

internal fun MobileComparison.reloadShortcut(event: KeyEvent): Boolean {
    if (event.keyCode != KeyEvent.KEYCODE_R || !event.hasModifiers(KeyEvent.META_CTRL_ON))
        return false
    if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) reload()
    return true
}

internal fun MobileComparison.leaderShortcut(event: KeyEvent): Boolean {
    if (separate || confirming) return false
    if (
        event.keyCode == KeyEvent.KEYCODE_Y &&
            event.hasModifiers(KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON)
    ) {
        if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) toggleField()
        return true
    }
    if (!event.hasModifiers(KeyEvent.META_CTRL_ON)) return false
    if (event.keyCode == KeyEvent.KEYCODE_D) {
        if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) inspect()
        return true
    }
    val pane =
        when (event.keyCode) {
            KeyEvent.KEYCODE_1 -> 0
            KeyEvent.KEYCODE_2 -> 1
            else -> return false
        }
    if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) chooseLeader(pane)
    return true
}

private fun BrowserState.promptCoversPage() =
    choosingLink ||
        current?.links?.current != null ||
        current?.questions?.current != null ||
        current?.uploads?.current != null ||
        downloads.active?.phase == SavePhase.Review

internal fun BrowserState.requestManualLock(lock: () -> Unit) {
    if (hasLocalEdits) show(Card.Hide) else lock()
}

/** Ctrl+Shift+K goes back and forth between following and mirroring. */
internal fun MobileComparison.modeShortcut(event: KeyEvent): Boolean {
    if (
        event.action != KeyEvent.ACTION_DOWN ||
            event.keyCode != KeyEvent.KEYCODE_K ||
            !event.hasModifiers(KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON)
    )
        return false
    if (event.repeatCount == 0) if (mirrors) follow() else mirror()
    return true
}

internal fun BrowserState.lockShortcut(event: KeyEvent, lock: () -> Unit): Boolean {
    if (
        !separate ||
            event.action != KeyEvent.ACTION_DOWN ||
            event.repeatCount != 0 ||
            event.keyCode != KeyEvent.KEYCODE_L ||
            !event.hasModifiers(KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON)
    )
        return false
    if (comparing == null && !reviewing && sheet == null && !promptCoversPage()) {
        requestManualLock(lock)
    }
    return true
}

internal fun BrowserState.shortcut(event: KeyEvent): Boolean {
    val state = this
    comparing?.let { pair ->
        if (
            pair.historyShortcut(event) ||
                pair.reloadShortcut(event) ||
                pair.modeShortcut(event) ||
                pair.leaderShortcut(event)
        )
            return true
        if (
            event.action == KeyEvent.ACTION_DOWN &&
                event.repeatCount == 0 &&
                (event.keyCode == KeyEvent.KEYCODE_ESCAPE ||
                    event.isCtrlPressed && event.keyCode == KeyEvent.KEYCODE_W)
        )
            return back()
        return false
    }
    if (!state.reviewing && event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) {
        if (
            state.fullscreen != null &&
                (event.keyCode == KeyEvent.KEYCODE_ESCAPE || event.keyCode == KeyEvent.KEYCODE_F11)
        )
            return state.back()
        if (event.isCtrlPressed && !event.isAltPressed) {
            when (event.keyCode) {
                KeyEvent.KEYCODE_T ->
                    if (event.isShiftPressed) state.restore() else state.show(Card.New)
                KeyEvent.KEYCODE_L,
                KeyEvent.KEYCODE_K -> state.show(if (state.row != null) Card.Address else Card.New)
                KeyEvent.KEYCODE_F -> state.show(Card.Find)
                KeyEvent.KEYCODE_H -> state.show(Card.History)
                KeyEvent.KEYCODE_W -> {
                    if (state.promptCoversPage()) return true
                    if (state.sheet != null) state.dismiss() else state.closeTab(state.selected)
                }
                KeyEvent.KEYCODE_N ->
                    state.show(
                        if (event.isShiftPressed) Card.NewSpace else Card.NewFolder,
                        state.side.spaceId,
                    )
                KeyEvent.KEYCODE_PAGE_UP,
                KeyEvent.KEYCODE_PAGE_DOWN -> {
                    if (
                        !event.hasModifiers(KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON) ||
                            state.sheet != null ||
                            state.promptCoversPage()
                    )
                        return false
                    val spaces = state.visibleSpaces()
                    val at = spaces.indexOfFirst { it.id == state.activeSpaceId() }
                    if (at < 0 || spaces.size < 2) return false
                    val delta = if (event.keyCode == KeyEvent.KEYCODE_PAGE_DOWN) 1 else -1
                    return state.chooseVisible(spaces[(at + delta).mod(spaces.size)])
                }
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
