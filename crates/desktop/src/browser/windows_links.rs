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
                "This lists Mellow Next for HTTP and HTTPS links on your Windows account. You choose the default in Windows. Links open in Preview. Use test pages only.",
            ),
            Self::Current(State::Registered) => (
                "Windows web links",
                "Mellow Next is listed in Default apps. Windows decides which browser opens HTTP and HTTPS links. Remove this entry before moving the folder.",
            ),
            Self::Current(State::Incomplete) => (
                "Finish adding Mellow Next?",
                "Some entries are missing. You can repair or remove this copy’s listing in Windows.",
            ),
            Self::Current(State::Conflict) => (
                "Another listing already exists",
                "This copy can’t change the existing listing. Remove it from the copy that added it.",
            ),
            Self::Current(State::Unavailable) => (
                "Can’t register this copy",
                "Extract the full ZIP to a local folder without a % sign in its path. Open Mellow Next from that folder.",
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
            "Remove from list…",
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
                    "Remove from list",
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
