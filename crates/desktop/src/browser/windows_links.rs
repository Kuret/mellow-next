use super::*;
use mellow_desktop::windows_links::{self as registration, State};

#[derive(Clone, Copy, Debug)]
pub(super) enum Review {
    Current(State),
    Remove,
    Failed,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Action {
    Review,
    Register,
    Remove,
    Settings,
}

impl Review {
    pub(super) fn header(self) -> (&'static str, &'static str) {
        match self {
            Self::Current(State::Available) => (
                "Add Mellow Next to Default apps?",
                "This adds Mellow Next to Default apps for HTTP and HTTPS links on your Windows account. You choose the default in Windows. Links open in Preview. Use test pages only.",
            ),
            Self::Current(State::Registered) => (
                "Windows web links",
                "Mellow Next is listed in Default apps. Windows decides which browser opens HTTP and HTTPS links. Remove this listing before moving or deleting the folder.",
            ),
            Self::Current(State::Incomplete) => (
                "The listing is incomplete",
                "Some entries are missing. Repair or remove this copy’s listing here.",
            ),
            Self::Current(State::Conflict) => (
                "Another listing already exists",
                "This copy can’t change the existing listing. Open the copy that added it and remove the listing there.",
            ),
            Self::Current(State::Unavailable) => (
                "Can’t add this copy to Default apps",
                "Extract the full ZIP, including the cef folder, to a local path without a % sign. Open Mellow Next from that folder.",
            ),
            Self::Remove => (
                "Remove Mellow Next from Default apps?",
                "If Mellow Next is your default browser, choose another one in Windows first. Your tabs and site data will stay here.",
            ),
            Self::Failed => (
                "Windows couldn’t update the listing",
                "Reopen Windows web links to check the listing and try again.",
            ),
        }
    }

    pub(super) fn items(self) -> Vec<Entry> {
        let back = Entry::new(
            "corner-left-up",
            "Back to Settings",
            Op::Menu(Panel::Settings),
        );
        let remove = Entry::new(
            "trash-2",
            "Remove listing…",
            Op::Menu(Panel::WebLinks(Self::Remove)),
        );
        let settings = Entry::new(
            "monitor",
            "Open Default apps",
            Op::WindowsLinks(Action::Settings),
        );
        let cancel = Entry::new("x", "Cancel", Op::Disabled);
        match self {
            Self::Current(State::Available) => vec![
                cancel,
                Entry::new(
                    "plus",
                    "Add to Default apps",
                    Op::WindowsLinks(Action::Register),
                ),
            ],
            Self::Current(State::Registered) => vec![settings, remove, back],
            Self::Current(State::Incomplete) => vec![
                back,
                Entry::new(
                    "refresh-cw",
                    "Repair listing",
                    Op::WindowsLinks(Action::Register),
                ),
                remove,
            ],
            Self::Remove => vec![
                cancel,
                settings,
                Entry::new(
                    "trash-2",
                    "Remove listing",
                    Op::WindowsLinks(Action::Remove),
                )
                .danger(),
            ],
            _ => vec![back],
        }
    }
}

impl Browser {
    pub(super) fn can_register_links(&self) -> bool {
        self.inbox.handles_default_profile() && !self.core.is_isolated()
    }
    pub(super) fn windows_links(&mut self, action: Action, at: Pos) {
        if !self.can_register_links() {
            return;
        }
        let review = match action {
            Action::Review => Review::Current(registration::state()),
            Action::Settings => {
                if !registration::open_settings() {
                    self.tell("Open Settings → Apps → Default apps in Windows.");
                }
                return;
            }
            Action::Register | Action::Remove => {
                match registration::change(matches!(action, Action::Register)) {
                    Ok(State::Registered) => Review::Current(State::Registered),
                    Ok(State::Available) => {
                        self.tell("Removed Mellow Next from Default apps.");
                        return;
                    }
                    Ok(state) => Review::Current(state),
                    Err(_) => Review::Failed,
                }
            }
        };
        self.popup(Panel::WebLinks(review), at);
    }
}
