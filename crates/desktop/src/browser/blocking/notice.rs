//! Two notes at the start. The rules of uBlock Origin are not carried over,
//! so this must be known before an engine opens a profile that still holds
//! them. The offer to hide cookie notices waits on the start page.
use super::*;
use std::fs;
use std::path::{Path, PathBuf};

const ANSWERED: &str = "ublock-origin-note";
const ADDON: &str = "uBlock0@raymondhill.net";

pub(in super::super) struct Migration {
    answer: PathBuf,
    folders: Vec<PathBuf>,
    proceed: bool,
}

fn children(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.symlink_metadata().is_ok_and(|meta| meta.is_dir()))
        .collect()
}

fn filled(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_some())
}

/// The engine profiles of one set of site data that hold uBlock Origin.
fn holders(store: &Path) -> Vec<PathBuf> {
    let gecko = store.join("gecko");
    let addon = gecko.join("extensions").join(format!("{ADDON}.xpi"));
    let data = gecko.join("browser-extension-data").join(ADDON);
    let mut found = vec![];
    // Builds with two Chromium engines kept this one apart. Later ones can
    // load the extension in either folder, which then has its storage.
    for name in ["chromium-ubo", "chromium"] {
        let path = store.join(name);
        let storage = path.join("Default/Local Extension Settings");
        if name == "chromium-ubo" && filled(&path) || filled(&storage) {
            found.push(path);
        }
    }
    if addon.exists() || filled(&data) {
        found.push(gecko);
    }
    found
}

/// Look in the site data of the ordinary Spaces and of every isolated one.
/// Synced, local and isolated profiles each have a folder of their own. Their
/// paths hold only random numbers, never the name of a Space.
fn search(data: &Path) -> Vec<PathBuf> {
    fn visit(dir: &Path, depth: u8, found: &mut Vec<PathBuf>) {
        for path in children(dir) {
            if path.ends_with("sites") {
                found.extend(children(&path).iter().flat_map(|store| holders(store)));
            } else if depth > 0 {
                visit(&path, depth - 1, found);
            }
        }
    }
    let mut found = vec![];
    visit(data, 4, &mut found);
    found.sort();
    found
}

impl Migration {
    /// None when there is nothing to tell or the owner has already answered.
    pub fn find(data: &Path) -> Option<Self> {
        let answer = data.join(ANSWERED);
        if answer.exists() {
            return None;
        }
        let folders = search(data);
        (!folders.is_empty()).then_some(Self {
            answer,
            folders,
            proceed: false,
        })
    }

    #[cfg(all(test, target_os = "linux"))]
    pub fn sample(data: &Path) -> Self {
        Self {
            answer: PathBuf::new(),
            folders: vec![data.join("sites/5f0c1b7e/chromium-ubo")],
            proceed: false,
        }
    }

    fn folder(&self) -> String {
        let shown = self.folders[0].display();
        match self.folders.len() {
            1 => shown.to_string(),
            2 => format!("{shown}\n{}", self.folders[1].display()),
            n => format!("{shown}\n{}\nand {} more", self.folders[1].display(), n - 2),
        }
    }
}

#[derive(Default)]
pub(in super::super) struct Cookies {
    /// Tab reached the card on the start page, and the button it is on.
    focus: Option<bool>,
    /// The answer could not be saved. Don't ask again until the next start.
    asked: bool,
}

const TITLE: &str = "Your uBlock Origin rules won’t be imported";
const DETAIL: &str = "Mellow Next now has its own blocker. It doesn’t import the rules you made in uBlock Origin. To keep them, choose Quit, open the previous version of Mellow Next and copy My filters from the uBlock Origin dashboard now. Do this before you change a blocking setting here: after that, the previous version can’t open this profile any more. Choose Continue only if you don’t need those rules.";

impl Browser {
    fn answer_migration(&mut self, proceed: bool, w: &mut Window, cx: &mut Cx) {
        if !proceed {
            self.request_close(w, cx);
            return;
        }
        let Some(note) = self.blocker.migration.take() else {
            return;
        };
        // Without this file the note comes back next time, which is harmless.
        if fs::write(&note.answer, "").is_err() {
            self.tell("Couldn’t save your answer. This note will appear again.");
        }
        self.open_lists();
        self.restore_window(cx);
        self.focus.focus(w, cx);
        cx.notify();
    }

    pub(in super::super) fn migration_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        cx.stop_propagation();
        let Some(note) = self.blocker.migration.as_mut() else {
            return;
        };
        match e.keystroke.key.as_str() {
            "enter" | "space" if !e.is_held => {
                let proceed = note.proceed;
                self.answer_migration(proceed, w, cx);
            }
            "left" => note.proceed = false,
            "right" => note.proceed = true,
            "tab" => note.proceed = !note.proceed,
            _ => {}
        }
        cx.notify();
    }

    pub(in super::super) fn migration_view(&self, cx: &mut Cx) -> Option<Stateful<Div>> {
        let note = self.blocker.migration.as_ref()?;
        let p = self.theme;
        let folder = note.folder();
        let mut actions = hbox().justify_end().gap(px(8.));
        for (proceed, label) in [(false, "Quit"), (true, "Continue")] {
            actions = actions.child(choice(
                p,
                label,
                !proceed,
                note.proceed == proceed,
                cx.listener(move |this, _, w, cx| this.answer_migration(proceed, w, cx)),
            ));
        }
        let card = popup_card(p)
            .id("ublock-note")
            .role(Role::Dialog)
            .aria_label(format!("{TITLE}. {DETAIL} Profile folder: {folder}"))
            .occlude()
            .w(px(460.))
            .max_w_full()
            .p(px(20.))
            .gap(px(13.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(TITLE),
            )
            .child(
                div()
                    .text_color(p.sub)
                    .line_height(px(20.))
                    .whitespace_normal()
                    .child(DETAIL),
            )
            .child(
                vbox()
                    .p(px(10.))
                    .gap(px(3.))
                    .rounded(px(9.))
                    .bg(p.field)
                    .child(caption("Profile folder", p.sub))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .whitespace_normal()
                            .child(folder),
                    ),
            )
            .child(actions.mt(px(3.)));
        Some(
            center()
                .id("ublock-note-layer")
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgba(0x0d102365))
                .p(px(12.))
                .child(card),
        )
    }

    /// Only on the start page of an ordinary Space, and never in the way:
    /// typing and Enter keep opening a new tab.
    pub(in super::super) fn offers_cookies(&self) -> bool {
        self.active.is_empty()
            && !self.core.is_isolated()
            && !self.blocker.cookies.asked
            && self.blocker.migration.is_none()
            && self
                .filters()
                .is_some_and(|filters| filters.offer_cookie_lists)
    }

    fn answer_cookies(&mut self, hide: bool, w: &mut Window, cx: &mut Cx) {
        self.blocker.cookies = Cookies {
            focus: None,
            asked: true,
        };
        self.filter(Action::Cookies(hide), None, Point::default(), w, cx);
        cx.notify();
    }

    /// Tab moves to the card, arrows or Tab between its buttons.
    pub(in super::super) fn cookie_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        let m = e.keystroke.modifiers;
        if m.control || m.alt || m.platform || !self.offers_cookies() {
            return false;
        }
        let focus = &mut self.blocker.cookies.focus;
        match (e.keystroke.key.as_str(), *focus) {
            ("tab", None) => *focus = Some(false),
            ("tab" | "left" | "right", Some(on)) => *focus = Some(!on),
            ("escape", Some(_)) => *focus = None,
            ("enter" | "space", Some(hide)) => {
                if !e.is_held {
                    self.answer_cookies(hide, w, cx);
                }
            }
            _ => return false,
        }
        cx.stop_propagation();
        cx.notify();
        true
    }

    pub(in super::super) fn cookie_card(&self, cx: &mut Cx) -> Option<Div> {
        if !self.offers_cookies() {
            return None;
        }
        let p = self.theme;
        let focus = self
            .blocker
            .cookies
            .focus
            .filter(|_| self.menu.is_none() && self.editing.is_none());
        let mut actions = hbox().justify_end().gap(px(6.));
        for (hide, label) in [(false, "Not now"), (true, "Hide notices")] {
            actions = actions.child(choice(
                p,
                label,
                !hide,
                focus == Some(hide),
                cx.listener(move |this, _, w, cx| this.answer_cookies(hide, w, cx)),
            ));
        }
        let card = popup_card(p)
            .id("cookie-offer")
            // Read out when the start page opens, without taking the focus.
            .role(Role::Status)
            .aria_label(format!("{COOKIE_TITLE} {COOKIE_DETAIL}"))
            .w(px(330.))
            .p(px(15.))
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(COOKIE_TITLE),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .line_height(px(18.))
                    .text_color(p.sub)
                    .whitespace_normal()
                    .child(COOKIE_DETAIL),
            )
            .child(actions);
        Some(div().absolute().left(px(15.)).bottom(px(14.)).child(card))
    }
}

pub(in super::super) const COOKIE_TITLE: &str = "Hide cookie notices?";
pub(in super::super) const COOKIE_DETAIL: &str = "Mellow Next can hide the cookie notices that sites show. It doesn’t answer them, and a few sites stop working without an answer. You can change this in Lists and rules.";

pub(in super::super) fn cookie_items() -> Vec<Entry> {
    vec![
        Entry::new("x", "Not now", Op::Filter(Action::Cookies(false))),
        Entry::new(
            "eye-off",
            "Hide cookie notices",
            Op::Filter(Action::Cookies(true)),
        ),
    ]
}

/// The accent marks the choice that changes nothing.
fn choice(
    p: Theme,
    label: &'static str,
    primary: bool,
    focused: bool,
    act: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .p(px(2.))
        .rounded(px(11.))
        .border_1()
        .border_color(if focused { p.accent } else { rgba(0) })
        .child(
            center()
                .id(label)
                .role(Role::Button)
                .aria_label(label)
                .when(focused, |el| el.aria_active_descendant())
                .cursor_pointer()
                .rounded(px(8.))
                .h(px(33.))
                .px(px(15.))
                .bg(if primary { p.accent } else { p.field })
                .text_color(if primary { p.panel } else { p.ink })
                .font_weight(FontWeight::MEDIUM)
                .hover(|s| s.opacity(0.82))
                .on_click(act)
                .child(label),
        )
}

#[cfg(test)]
mod unit {
    use super::{Migration, PathBuf, fs};

    #[test]
    fn the_note_names_every_profile_with_ublock_origin_and_comes_once() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path();
        assert!(Migration::find(data).is_none());
        let make = |path: &str| {
            let path = data.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        };
        // Stock profiles hold no extension.
        make("sites/a1/chromium/Default/Preferences");
        make("sites/a1/gecko/prefs.js");
        assert!(Migration::find(data).is_none());
        make("sites/a1/gecko/extensions/uBlock0@raymondhill.net.xpi");
        make("spaces/s1/p1/sites/b2/chromium-ubo/Local State");
        make("sites/c3/chromium/Default/Local Extension Settings/abc/LOG");
        let note = Migration::find(data).unwrap();
        let found: Vec<_> = note
            .folders
            .iter()
            .map(|path| path.strip_prefix(data).unwrap().as_os_str())
            .collect();
        assert_eq!(
            found,
            [
                PathBuf::from_iter(["sites", "a1", "gecko"]),
                PathBuf::from_iter(["sites", "c3", "chromium"]),
                PathBuf::from_iter(["spaces", "s1", "p1", "sites", "b2", "chromium-ubo"]),
            ]
            .map(PathBuf::into_os_string)
        );
        assert!(note.folder().ends_with("and 1 more"));
        assert!(!note.proceed, "Enter must not give the rules up");
        fs::write(&note.answer, "").unwrap();
        assert!(Migration::find(data).is_none());
    }
}
