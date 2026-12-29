use super::*;
use mellow_host::acceleration;

pub(super) fn details(saved: bool) -> &'static str {
    if acceleration::overridden() {
        return "A launch setting overrides your choice. Unset MELLOW_ACCELERATED and restart Mellow Next to use the saved setting.";
    }
    if saved != acceleration::shared() {
        return if saved {
            "Restart Mellow Next to use the GPU on supported pages. Software rendering is still selected for this session."
        } else {
            "Restart Mellow Next to use software rendering. Hardware acceleration is still selected for this session."
        };
    }
    if cfg!(windows) {
        "Let Chromium try the GPU on this device. Preview and password-protected Spaces always use software rendering. Restart after a change."
    } else {
        "Let Chromium and Gecko try the GPU on this device. Preview and password-protected Spaces always use software rendering. Restart after a change."
    }
}

impl Browser {
    pub(super) fn page_graphics(&mut self, choice: Option<bool>, at: Pos) {
        if self.core.is_isolated() || self.sidebar.locked {
            return;
        }
        let Some(enabled) = choice else {
            self.popup(Panel::Acceleration(self.core.acceleration_preference()), at);
            return;
        };
        match self.core.save_acceleration_preference(enabled) {
            Err(error) => self.tell(error.to_string()),
            Ok(()) if acceleration::overridden() || enabled != acceleration::shared() => {
                self.tell(details(enabled));
            }
            Ok(()) => self.tell("This session already uses that setting."),
        }
    }
}
