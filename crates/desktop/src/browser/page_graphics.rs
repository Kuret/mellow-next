use super::*;
use mellow_host::acceleration;

pub(super) fn details(saved: bool) -> &'static str {
    if acceleration::overridden() {
        return "MELLOW_ACCELERATED overrides your saved choice for this launch. Restart without it to use the saved setting.";
    }
    if saved != acceleration::shared() {
        return if saved {
            "Restart Mellow Next to use the GPU on supported pages. This session still uses software rendering."
        } else {
            "Restart Mellow Next to use software rendering. This session still requests hardware acceleration."
        };
    }
    if cfg!(windows) {
        "Let Chromium try the GPU on this device. Preview and protected Spaces always use software rendering. Restart after a change."
    } else {
        "Let Chromium try the GPU on Wayland. Gecko needs exactly one accessible graphics device. Preview and protected Spaces always use software rendering. Restart after a change."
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
