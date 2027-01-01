//! Keep the Finder highlight on a result while sync changes the list. Enter
//! never opens the row that took the place of a closed or renamed tab.
use super::{Entry, Op, Panel};

#[derive(Debug, PartialEq)]
enum Key {
    Submit,
    Login(u64, super::passwords::Action),
    Tab(String),
    Partner(String, String),
    Address(String),
    Space(String),
    Command(String, String),
}

impl Key {
    fn of(entry: &Entry) -> Self {
        match &entry.op {
            Op::Submit => Self::Submit,
            Op::Password(screen, action) => Self::Login(*screen, *action),
            // Titles, folders and Spaces can change without changing the tab.
            Op::Switch(_, id) | Op::Select(id) => Self::Tab(id.clone()),
            Op::Split(_, pick, _) => Self::Partner(pick.id.clone(), pick.position_id.clone()),
            Op::Visit(url, _) => Self::Address(url.clone()),
            Op::Isolated(id) => Self::Space(id.clone()),
            Op::Protected(Some(space)) => Self::Space(space.id.clone()),
            // The cursor follows new visits. The row still turns the page.
            Op::TurnVisits(_) => Self::Command(entry.label.clone(), String::new()),
            // This opens the current list, whichever conflicts it holds.
            Op::Menu(Panel::ReviewEdits(_)) => Self::Command(entry.label.clone(), String::new()),
            // The label and arguments tell “Work offline” from “Resume sync”
            // and an action on this tab from the same action on another.
            op => Self::Command(entry.label.clone(), format!("{op:?}")),
        }
    }
}

#[derive(Default)]
pub(super) struct Choice {
    key: Option<Key>,
    place: usize,
    browsing: bool,
}

impl Choice {
    pub fn pick(&mut self, entries: &[Entry], index: usize) {
        self.key = entries.get(index).map(Key::of);
        self.place = index;
        self.browsing = false;
    }

    /// Whether nothing has been highlighted since the text changed.
    pub fn unset(&self) -> bool {
        self.key.is_none()
    }

    /// A new page replaced the list. Whoever was moving through the results
    /// continues on it, and anyone in the text field stays there.
    pub fn land(&mut self, entries: &[Entry], index: usize) {
        let browsing = self.browsing;
        self.pick(entries, index);
        self.browsing = browsing;
    }

    /// Editing the text hands accessibility focus back to the field. The
    /// highlight and what Enter opens stay the same.
    pub fn edit(&mut self) {
        self.browsing = false;
    }

    /// Whether the keyboard last moved the highlight instead of the caret.
    pub fn browsing(&self) -> bool {
        self.browsing
    }

    /// A command can be listed twice. Prefer the copy nearest the last place,
    /// or the arrow keys could never get past the second one.
    pub fn find(&self, entries: &[Entry]) -> Option<usize> {
        let key = self.key.as_ref()?;
        (0..entries.len())
            .filter(|&i| Key::of(&entries[i]) == *key)
            .min_by_key(|i| i.abs_diff(self.place))
    }

    /// Returns the new index when the highlighted result has moved.
    pub fn follow(&mut self, entries: &[Entry]) -> Option<usize> {
        let index = self.find(entries).filter(|i| *i != self.place)?;
        self.place = index;
        Some(index)
    }

    /// After a result disappears, the next key highlights the row in its place.
    pub fn step(
        &mut self,
        entries: &[Entry],
        next: impl FnOnce(usize) -> Option<usize>,
    ) -> Option<usize> {
        let last = entries.len().checked_sub(1)?;
        let index = match self.find(entries) {
            Some(index) => next(index)?,
            None => self.place.min(last),
        };
        self.pick(entries, index);
        self.browsing = true;
        Some(index)
    }

    /// Only a list that offered nothing falls back to the typed text. A
    /// result that disappeared does nothing, not even a search.
    pub fn op(&self, entries: &[Entry]) -> Op {
        match (&self.key, self.find(entries)) {
            (None, _) => Op::Submit,
            (_, Some(index)) => entries[index].op.clone(),
            (_, None) => Op::Disabled,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn search() -> Entry {
        Entry::new("search", "docs", Op::Submit)
    }
    fn tab(space: &str, id: &str, title: &str) -> Entry {
        Entry::new("", title, Op::Switch(space.into(), id.into()))
    }
    fn visit(url: &str) -> Entry {
        Entry::new("history", "Docs", Op::Visit(url.into(), false))
    }
    fn down(choice: &mut Choice, entries: &[Entry]) -> Option<usize> {
        choice.step(entries, |i| Some((i + 1) % entries.len()))
    }
    fn picked(entries: &[Entry], index: usize) -> Choice {
        let mut choice = Choice::default();
        choice.pick(entries, index);
        choice
    }
    fn opens(choice: &Choice, entries: &[Entry], tab: &str) -> bool {
        matches!(choice.op(entries), Op::Switch(_, id) if id == tab)
    }

    #[test]
    fn only_a_keyboard_step_moves_accessibility_focus_to_a_result() {
        let entries = [search(), tab("home", "alpha", "Docs Alpha")];
        let mut choice = picked(&entries, 0);
        assert!(!choice.browsing());
        assert_eq!(choice.step(&[], Some), None);
        assert!(!choice.browsing());
        down(&mut choice, &entries);
        assert!(choice.browsing());
        choice.edit();
        assert!(!choice.browsing());
        assert!(opens(&choice, &entries, "alpha"));
        down(&mut choice, &entries);
        choice.pick(&entries, 0);
        assert!(!choice.browsing());
    }

    #[test]
    fn enter_follows_a_tab_that_moves_or_gets_a_new_title() {
        let before = [
            search(),
            tab("home", "alpha", "Docs Alpha"),
            tab("home", "beta", "Docs Beta"),
            tab("home", "gamma", "Docs Gamma"),
        ];
        let mut choice = picked(&before, 0);
        down(&mut choice, &before);
        assert_eq!(down(&mut choice, &before), Some(2));
        assert!(opens(&choice, &before, "beta"));

        let closed = [
            search(),
            tab("home", "beta", "Docs Beta"),
            tab("home", "gamma", "Docs Gamma"),
        ];
        // Enter can arrive before the next frame.
        assert!(opens(&choice, &closed, "beta"));
        assert_eq!(choice.follow(&closed), Some(1));
        assert_eq!(choice.follow(&closed), None);

        let moved = [
            search(),
            tab("home", "gamma", "Docs Gamma"),
            tab("work", "beta", "Reference docs"),
        ];
        assert_eq!(choice.follow(&moved), Some(2));
        assert!(matches!(
            choice.op(&moved),
            Op::Switch(space, id) if space == "work" && id == "beta"
        ));
    }

    #[test]
    fn a_missing_result_does_nothing_until_the_next_pick() {
        let before = [
            search(),
            tab("home", "beta", "Docs Beta"),
            tab("home", "gamma", "Docs Gamma"),
        ];
        let after = [search(), tab("home", "gamma", "Docs Gamma")];
        let mut choice = picked(&before, 1);
        assert_eq!(choice.follow(&after), None);
        assert_eq!(choice.find(&after), None);
        for list in [&after[..], &after[..1], &[]] {
            assert!(matches!(choice.op(list), Op::Disabled));
        }
        assert_eq!(down(&mut choice, &after), Some(1));
        assert!(opens(&choice, &after, "gamma"));

        // The last row disappeared.
        assert_eq!(down(&mut choice, &after[..1]), Some(0));
        assert!(matches!(choice.op(&after[..1]), Op::Submit));

        // Typing starts over at the first result.
        let mut choice = picked(&before, 1);
        choice.pick(&after, 0);
        assert!(matches!(choice.op(&after), Op::Submit));
    }

    #[test]
    fn the_first_highlight_is_tracked_and_an_empty_list_submits_the_text() {
        let before = [tab("home", "a", "A"), tab("home", "b", "B")];
        let mut choice = picked(&before, 0);
        let after = [tab("home", "new", "0"), tab("home", "a", "A")];
        assert_eq!(choice.follow(&after), Some(1));
        assert!(matches!(choice.op(&before[1..]), Op::Disabled));

        let mut choice = picked(&[], 0);
        assert!(matches!(choice.op(&[]), Op::Submit));
        assert_eq!(down(&mut choice, &[]), None);
        // A row nobody highlighted cannot be opened when it arrives.
        assert!(matches!(choice.op(&before), Op::Submit));
        assert_eq!(down(&mut choice, &before), Some(0));
        assert!(opens(&choice, &before, "a"));
    }

    #[test]
    fn history_split_and_recovered_results_keep_their_own_identity() {
        let split = |id: &str| {
            let row = mellow_session::Row {
                id: id.into(),
                ..Default::default()
            };
            Entry::new("", "Docs", Op::Split("first".into(), (&row).into(), true))
        };
        let page = |id: &str| Entry::new("", "Recovered · Docs", Op::Select(id.into()));
        let space = |id: &str, label: &str| {
            let entry = mellow_session::ProtectedEntry {
                id: id.into(),
                label: label.into(),
            };
            Entry::new("lock", label, Op::Protected(Some(entry)))
        };
        for (wanted, renamed, other) in [
            (visit("https://a.test/"), None, visit("https://b.test/")),
            (split("a"), None, split("b")),
            (page("local-1"), None, page("local-2")),
            (
                space("a", "Space 1"),
                Some(space("a", "Space 2")),
                space("b", "Space 1"),
            ),
            // A closed tab can return as history. That is another result.
            (tab("home", "a", "Docs"), None, visit("https://a.test/")),
        ] {
            let choice = picked(std::slice::from_ref(&wanted), 0);
            let list = [other.clone(), renamed.unwrap_or(wanted)];
            assert_eq!(choice.find(&list), Some(1));
            assert!(matches!(choice.op(&[other]), Op::Disabled));
        }
    }

    #[test]
    fn a_new_page_keeps_the_keyboard_where_it_was() {
        let older = |cursor: &str| {
            Entry::new(
                "arrow-down",
                "Older visits",
                Op::TurnVisits(Some(cursor.into())),
            )
        };
        let before = [visit("https://a.test/"), older("1")];
        let mut choice = Choice::default();
        assert!(choice.unset());
        choice.pick(&before, 0);
        assert!(!choice.unset());
        down(&mut choice, &before);
        // Another device added a visit, which moved the end of this page.
        let moved = [visit("https://new.test/"), older("2")];
        assert_eq!(choice.find(&moved), Some(1));

        let next = [visit("https://b.test/")];
        choice.land(&next, 0);
        assert!(choice.browsing());
        assert_eq!(choice.find(&next), Some(0));
        choice.edit();
        choice.land(&before, 0);
        assert!(!choice.browsing());
    }

    #[test]
    fn a_command_cannot_change_direction_or_target_under_the_highlight() {
        let online = |on| {
            let label = if on { "Resume sync" } else { "Work offline" };
            Entry::new("cloud", label, Op::Online(on))
        };
        let folder = |id: &str| Entry::new("", "Move to…", Op::Menu(Panel::Move(id.into())));
        for (before, after) in [(online(false), online(true)), (folder("a"), folder("b"))] {
            let choice = picked(&[before], 0);
            assert!(matches!(choice.op(&[after]), Op::Disabled));
        }

        let review = |count| {
            let edit = mellow_session::EditReview {
                token: "edit".into(),
                space: "home".into(),
                revision: "1".into(),
                kind: "Title".into(),
                current: "Docs".into(),
                mine: "Docs Beta".into(),
                blocked: None,
            };
            let edits = Arc::new(vec![edit; count]);
            Entry::new(
                "pencil",
                "Review conflicts",
                Op::Menu(Panel::ReviewEdits(edits)),
            )
        };
        let choice = picked(&[review(1)], 0);
        assert!(matches!(
            choice.op(&[review(2)]),
            Op::Menu(Panel::ReviewEdits(edits)) if edits.len() == 2
        ));
    }

    #[test]
    fn arrows_pass_a_command_that_is_listed_twice() {
        let menu = |label: &str, panel| Entry::new("", label, Op::Menu(panel));
        let list = [
            menu("Sync", Panel::Sync),
            menu("Appearance", Panel::Appearance),
            menu("Sync", Panel::Sync),
            menu("Isolated Spaces", Panel::Spaces),
        ];
        let mut choice = picked(&list, 0);
        for index in [1, 2, 3, 0] {
            assert_eq!(down(&mut choice, &list), Some(index));
            assert_eq!(choice.find(&list), Some(index));
        }
    }
}
