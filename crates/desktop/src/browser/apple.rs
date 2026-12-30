//! Reserve only browser commands in a native page. Editing shortcuts,
//! text composition, pointer tracking and scrolling remain with AppKit.
use super::*;

#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(no_json)]
struct BrowserShortcut(&'static str);

struct Bound;
impl Global for Bound {}

pub(super) fn bindings(cx: &mut App) {
    if cx.has_global::<Bound>() {
        return;
    }
    cx.bind_keys(
        keys::NATIVE_SHORTCUTS
            .iter()
            .copied()
            .map(|key| KeyBinding::new(key, BrowserShortcut(key), Some("MellowWebKit"))),
    );
    cx.set_global(Bound);
}

impl Browser {
    pub(super) fn native_tab(&self, id: &str, view: NativeView, cx: &mut Cx) -> Stateful<Div> {
        view.reserve_action::<BrowserShortcut>();
        let mut hit = div().id("native-input").absolute().inset_0().size_full();
        for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
            let tab = id.to_owned();
            // The transparent overlay hears the press before the native
            // view. Never synthesize a second event or take its focus.
            hit = hit.on_mouse_down(
                button,
                cx.listener(move |this, _, w, cx| {
                    if this.core.is_protected() && !this.core.protected_input() {
                        this.close_partition(cx);
                        cx.stop_propagation();
                        return;
                    }
                    if !this.accepts_typing(w) {
                        cx.stop_propagation();
                        return;
                    }
                    this.selection.clear();
                    if this.active != tab {
                        this.active = tab.clone();
                        this.saved();
                    }
                    if let Some(page) = this.pages.get_mut(&tab) {
                        page.native_gesture();
                    }
                    cx.notify();
                }),
            );
        }
        div()
            .id("webkit-tab")
            .absolute()
            .inset_0()
            .size_full()
            .key_context("MellowWebKit")
            .on_action(cx.listener(|this, action: &BrowserShortcut, w, cx| {
                if let Ok(keystroke) = Keystroke::parse(action.0) {
                    this.keydown(
                        &KeyDownEvent {
                            keystroke,
                            is_held: false,
                            prefer_character_input: false,
                        },
                        w,
                        cx,
                    );
                }
            }))
            .child(view)
            .child(hit)
    }
}
