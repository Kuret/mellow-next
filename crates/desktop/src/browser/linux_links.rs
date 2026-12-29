use super::*;
use mellow_desktop::linux_links::{self as registration, Options, State};

pub(super) const LABEL: &str = "Linux web links";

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
}

impl Review {
    pub(super) fn header(self) -> (&'static str, &'static str) {
        match self {
            Self::Current(State::Available(_)) => (
                "Add Mellow Next to the applications menu?",
                "This lists Mellow Next for HTTP and HTTPS links on your account. Your desktop chooses the default browser. Links open in Preview. Use test pages only.",
            ),
            Self::Current(State::Registered(_)) => (
                LABEL,
                "This copy is in the applications menu. Remove the listing before you move the folder or change the launch options.",
            ),
            Self::Current(State::Conflict) => (
                "Can’t change the desktop entry",
                "Check for another copy of Mellow Next or a custom desktop entry. The applications folder must be private to your account.",
            ),
            Self::Current(State::Unavailable) => (
                "Can’t add this copy to the applications menu",
                "Extract the complete Linux archive to a folder without % or = in its path. Open Mellow Next from that folder.",
            ),
            Self::Remove => (
                "Remove Mellow Next from the applications menu?",
                "If Mellow Next is your default browser, choose another one in your desktop settings first. Your tabs and site data will stay here.",
            ),
            Self::Failed => (
                "Couldn’t update the listing",
                "Check that you can write to your applications folder and try again.",
            ),
        }
    }

    pub(super) fn items(self) -> Vec<Entry> {
        let back = Entry::new(
            "corner-left-up",
            "Back to Settings",
            Op::Menu(Panel::Settings),
        );
        let cancel = Entry::new("x", "Cancel", Op::Disabled);
        let options = |selection: Options| match (selection.ubo, selection.webkit) {
            (false, false) => "Standard launch",
            (true, false) => "Chromium with uBlock Origin",
            (false, true) => "Standard launch with WebKit",
            (true, true) => "Chromium with uBlock Origin, plus WebKit",
        };
        match self {
            Self::Current(State::Available(selection)) => vec![
                cancel,
                Entry::new(
                    "plus",
                    "Add to applications menu",
                    Op::ConfigureLinks(Action::Register),
                )
                .note(options(selection)),
            ],
            Self::Current(State::Registered(selection)) => vec![
                back,
                Entry::new(
                    "trash-2",
                    "Remove listing…",
                    Op::Menu(Panel::WebLinks(Self::Remove)),
                )
                .note(options(selection)),
            ],
            Self::Remove => vec![
                cancel,
                Entry::new(
                    "trash-2",
                    "Remove listing",
                    Op::ConfigureLinks(Action::Remove),
                )
                .danger(),
            ],
            _ => vec![back],
        }
    }
}

impl Browser {
    pub(super) fn configure_links(&mut self, action: Action, at: Pos) {
        if !self.can_register_links() {
            return;
        }
        let review = match action {
            Action::Review => Review::Current(registration::state()),
            Action::Register | Action::Remove => {
                match registration::change(matches!(action, Action::Register)) {
                    Ok(State::Available(_)) if matches!(action, Action::Remove) => {
                        self.tell("Removed Mellow Next from the applications menu.");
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
