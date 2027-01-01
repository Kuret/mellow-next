use super::*;
use mellow_host::acceleration;

pub(super) fn details(saved: bool) -> &'static str {
    if acceleration::overridden() {
        return "MELLOW_ACCELERATED overrides your saved choice for this launch. Restart without it to use the saved setting.";
    }
    if saved && acceleration::unsupported() {
        return "Mellow Next found no graphics device it can use, so pages use software rendering.";
    }
    if saved != acceleration::shared() {
        return if saved {
            "Restart Mellow Next to use the GPU on supported pages. This session still uses software rendering."
        } else {
            "Restart Mellow Next to use software rendering. This session still requests hardware acceleration."
        };
    }
    if cfg!(windows) {
        "Chromium uses the GPU when this device and its driver support it. Preview and protected Spaces always use software rendering. Restart after a change."
    } else {
        "Chromium uses the GPU on Wayland when this device and its driver support it. Gecko needs exactly one accessible graphics device. Preview and protected Spaces always use software rendering. Restart after a change."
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
            Ok(())
                if acceleration::overridden()
                    || enabled != acceleration::shared()
                    || (enabled && acceleration::unsupported()) =>
            {
                self.tell(details(enabled));
            }
            Ok(()) => self.tell("This session already uses that setting."),
        }
    }
}
