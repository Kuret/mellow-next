use super::*;
use Entry as Item;
use Op::{Menu, Sheet as Show};
use Panel::*;
use command::State;

fn marked(yes: bool, glyph: &'static str) -> &'static str {
    if yes { "check" } else { glyph }
}
fn developer_tools(page: &super::Page) -> Entry {
    let label = if page.inspecting() {
        "Close Developer Tools"
    } else {
        "Developer Tools"
    };
    Item::new("square-terminal", label, Op::Inspect(None)).hint("F12")
}

fn split_items(items: &mut Vec<Entry>, id: &str, split: Layout) {
    let nested = split.panes.len() > 2;
    items.push(Item::new(
        "arrow-left-right",
        if nested {
            "Swap with next pane"
        } else {
            "Swap panes"
        },
        Op::SwapPane {
            grid: split.grid_id.clone(),
            expected: split.revision.clone(),
            tab: id.into(),
        },
    ));
    if nested {
        items.push(Item::new(
            "arrow-up-right",
            "Remove tab from split",
            Op::Unsplit {
                grid: split.grid_id.clone(),
                expected: split.revision.clone(),
                only: Some(id.into()),
            },
        ));
    }
    items.push(Item::new(
        "square",
        if nested {
            "Remove entire split"
        } else {
            "Remove split"
        },
        Op::Unsplit {
            grid: split.grid_id,
            expected: split.revision,
            only: None,
        },
    ));
}

fn relative_moves(items: &mut Vec<Entry>, row: &Row, space: &str) {
    let op = |action| {
        Op::Relative(
            action,
            row.id.clone(),
            row.position_id.clone(),
            space.into(),
        )
    };
    items.push(Item::new("arrow-up", "Move up", op(Edit::MoveUp)).gap());
    items.push(Item::new("arrow-down", "Move down", op(Edit::MoveDown)));
    if row.depth > 0 {
        items.push(Item::new(
            "corner-left-up",
            "Move out of folder",
            op(Edit::Outdent),
        ));
    }
}

// The sidebar contains the full tree in display order, even below
// collapsed folders. Stop skipping at the next sibling or ancestor.
fn move_folders<'a>(rows: &'a [Row], source: &'a str) -> impl Iterator<Item = &'a Row> {
    let mut skipped = None;
    rows.iter().filter(move |row| {
        if skipped.is_some_and(|depth| row.depth > depth) {
            return false;
        }
        skipped = (row.folder && row.id == source).then_some(row.depth);
        row.folder && skipped.is_none()
    })
}

/// Only a saved tab that shows its own address can be compared. Preview has
/// no tab, and a form result or a recovered page has no address to open.
fn comparable(document: &mellow_desktop::document::Document, address: &str, preview: bool) -> bool {
    !preview && !document.private_result && !document.detached() && document.url == address
}

impl Browser {
    fn sound_item(&self, id: &str) -> Entry {
        let muted = self.muted.contains(id);
        let item = Item::new(
            if muted { "volume-2" } else { "volume-x" },
            if muted { "Unmute tab" } else { "Mute tab" },
            Op::Mute(id.to_owned(), !muted),
        );
        if id == self.active {
            item.hint("Ctrl M")
        } else {
            item
        }
    }

    fn review_menu(&self) -> Option<Entry> {
        if self.sidebar.conflicts == 0 {
            return None;
        }
        let choices = self.core.edit_reviews(self.sidebar.space_id.clone());
        let count = choices.len();
        (count > 0).then(|| {
            Item::new(
                "pencil",
                "Review conflicts",
                Menu(ReviewEdits(Arc::new(choices))),
            )
            .hint(format!("{count}  ›"))
        })
    }

    pub(super) fn saved_menus(&self) -> Vec<Entry> {
        let saved = self.core.saved_tabs(self.sidebar.space_id.clone());
        let mut entries: Vec<_> = self.review_menu().into_iter().collect();
        for (offline, label) in [(true, "Offline addresses"), (false, "Recently closed")] {
            let count = saved.iter().filter(|tab| tab.offline == offline).count();
            if count > 0 {
                entries.push(
                    Item::new(
                        if offline { "hard-drive" } else { "history" },
                        label,
                        Menu(SavedTabs(offline)),
                    )
                    .hint(format!("{count}  ›")),
                );
            }
        }
        entries
    }

    pub(super) fn comparison_adapters(&self, address: &str) -> Adapters {
        Adapters::installed()
            .for_comparison(address, self.core.is_isolated() || self.preview.is_some())
    }

    pub(super) fn comparison_source(&self, id: &str) -> Option<(&Row, &'static str)> {
        let row = self.sidebar.rows.iter().find(|r| r.id == id)?;
        let p = self.pages.get(id)?;
        if !comparable(&p.document, &row.url, self.preview.is_some())
            || p.crashed()
            || p.switching().is_some()
        {
            return None;
        }
        let installed = self.comparison_adapters(&row.url);
        (installed.supports(p.engine) && installed.available().count() > 1)
            .then_some((row, p.engine))
    }

    pub(super) fn partition_entries(&self) -> Vec<Entry> {
        if self.core.is_isolated() {
            return vec![];
        }
        let mut entries: Vec<_> = self
            .core
            .isolated_spaces()
            .into_iter()
            .map(|entry| Item::new("box", entry.label, Op::Isolated(entry.id)).hint("Isolated"))
            .collect();
        entries.extend(
            self.core
                .protected_spaces()
                .into_iter()
                .map(|entry| Item::new("lock", entry.label.clone(), Op::Protected(Some(entry)))),
        );
        entries.push(Item::new("box", "New isolated Space", Show(Sheet::NewIsolated)).gap());
        entries
    }

    pub(super) fn items(&self, panel: &Panel) -> Vec<Entry> {
        let active = &self.active;
        let s = &self.sidebar;
        let current = &s.space_id;
        let pref = &self.prefs;
        let mut v = vec![];
        match panel {
            App => {
                v.push(Item::new("plus", "New tab", Show(Sheet::New)).hint("Ctrl T"));
                v.push(
                    Item::new("folder-plus", "New folder", Show(Sheet::NewFolder)).hint("Ctrl N"),
                );
                if self.core.is_isolated() {
                    v.push(Item::new("lock", "Lock Space", Op::Lock).hint("Ctrl Shift L"));
                    v.push(Item::new("layers", "Back to Spaces", Op::ReturnToSpaces));
                } else {
                    v.push(
                        Item::new("layers", "New Space", Show(Sheet::NewSpace))
                            .hint("Ctrl Shift N"),
                    );
                }
                if !self.interrupted.is_empty() {
                    v.push(Item::new("history", "Unfinished moves", Menu(Interrupted)));
                }
                v.push(Item::new("house", "Start page", Op::NewHome));
                v.push(
                    Item::new("history", "History", Menu(History))
                        .gap()
                        .hint("Ctrl H"),
                );
                if !self.core.is_protected() {
                    v.push(Item::new("download", "Downloads", Menu(Downloads)).hint("Ctrl J"));
                }
                v.push(Item::new("undo-2", "Reopen closed tab", Op::Reopen).hint("Ctrl Shift T"));
                if !active.is_empty() {
                    v.push(
                        Item::new("search", "Find in page", Show(Sheet::Find))
                            .gap()
                            .hint("Ctrl F"),
                    );
                    if self.row(active).is_some() {
                        v.push(
                            Item::new(
                                "columns-2",
                                "Split with…",
                                Show(Sheet::Split(active.clone(), false)),
                            )
                            .hint("Ctrl Shift S"),
                        );
                        v.push(
                            Item::new(
                                "code-xml",
                                "Rendering engine",
                                Menu(Engine(Edit::TabEngine, active.clone())),
                            )
                            .hint("Ctrl E"),
                        );
                    }
                    if let Some(page) = self.page().filter(|p| p.can_inspect()) {
                        v.push(developer_tools(page));
                    }
                    if self.recovered_here(active)
                        && let Some(url) = self.page().and_then(|page| page.detached_address())
                    {
                        v.push(Item::new(
                            "arrow-up-right",
                            "Reopen address in a new tab",
                            Op::ReopenAddress(active.clone(), url.to_owned()),
                        ));
                    }
                    v.push(Item::new("link", "Copy address", Op::Copy(self.url())));
                    v.push(Item::new("shield", "Page protections", Menu(Protection)));
                    v.push(self.sound_item(active));
                }
                v.push(
                    Item::new(
                        "panel-left",
                        if pref.compact {
                            "Dock sidebar"
                        } else {
                            "Hide sidebar"
                        },
                        Op::Compact,
                    )
                    .gap()
                    .hint("Ctrl B"),
                );
                v.push(
                    Item::new(
                        "maximize",
                        if self.full {
                            "Exit full screen"
                        } else {
                            "Full screen"
                        },
                        Op::Fullscreen,
                    )
                    .hint("F11"),
                );
                v.push(Item::new("settings", "Settings", Menu(Settings)).hint("Ctrl ,"));
                v.push(Item::new("cloud", "Sync", Menu(Sync)).hint(s.status.clone()));
            }
            #[cfg(any(windows, target_os = "linux"))]
            Acceleration(saved) => {
                for (active, icon, title) in [
                    (true, "zap", "Use hardware acceleration"),
                    (false, "monitor", "Use software rendering"),
                ] {
                    v.push(Item::new(
                        marked(active == *saved, icon),
                        title,
                        Op::PageGraphics(Some(active)),
                    ));
                }
                v.push(Item::new("arrow-left", "Back to Settings", Menu(Settings)).gap());
            }
            #[cfg(target_os = "linux")]
            OptionalEngines(review) => return review.items(),
            PasswordSettings(screen) => return self.password_settings_items(screen),
            Settings => {
                v.push(
                    Item::new("palette", "Appearance", Menu(Appearance))
                        .hint(pref.appearance.clone()),
                );
                v.push(
                    Item::new("image", "Start page artwork", Op::Wallpaper)
                        .hint(if pref.wallpaper { "On" } else { "Off" }),
                );
                v.push(
                    Item::new("panel-right", "Sidebar side", Op::Flip).hint(if pref.right_side {
                        "Right"
                    } else {
                        "Left"
                    }),
                );
                v.push(
                    Item::new("search", "Search engine", Menu(Provider))
                        .gap()
                        .hint(pref.search.clone()),
                );
                v.push(
                    Item::new(
                        "code-xml",
                        "Default engine",
                        Menu(Engine(Edit::GlobalEngine, "".into())),
                    )
                    .hint(if s.global_engine == "Inherit" {
                        "Platform default"
                    } else {
                        &s.global_engine
                    }),
                );
                #[cfg(target_os = "linux")]
                if !self.core.is_isolated() {
                    v.push(Item::new(
                        "compass",
                        engine_options::LABEL,
                        Op::ConfigureEngines(engine_options::Action::Open),
                    ));
                }
                #[cfg(any(windows, target_os = "linux"))]
                if !self.core.is_isolated() {
                    v.push(Item::new(
                        "zap",
                        "Hardware acceleration",
                        Op::PageGraphics(None),
                    ));
                }
                v.push(Item::new(
                    "layers",
                    "Space settings",
                    Menu(Space(current.clone())),
                ));
                v.push(
                    Item::new("history", "Remember visits", Op::Remember)
                        .note(if self.syncs_visits() {
                            "New visits sync to linked devices"
                        } else {
                            "Visits stay on this device"
                        })
                        .gap()
                        .hint(if pref.remember_history { "On" } else { "Off" }),
                );
                v.push(Item::new(
                    "key-round",
                    "1Password",
                    Menu(PasswordSettings(passwords::Screen::Settings)),
                ));
                v.push(Item::new("hard-drive", "Site data", Menu(Sites)).hint(
                    if self.temporary_restart() {
                        "Temporary session"
                    } else if self.storage.generation().is_some() {
                        "Saved"
                    } else {
                        "Temporary"
                    },
                ));
                #[cfg(any(windows, target_os = "linux"))]
                if self.can_register_links() {
                    v.push(Item::new(
                        "globe",
                        web_links::LABEL,
                        Op::ConfigureLinks(web_links::Action::Review),
                    ));
                }
                v.push(Item::new("shield", "Page protections", Menu(Protection)));
                v.push(self.lists_entry());
                v.push(Item::new("cloud", "Sync", Menu(Sync)).hint(s.status.clone()));
                if !self.core.is_isolated() {
                    v.push(Item::new("layers", "Isolated Spaces", Menu(Spaces)));
                }
                if !self.core.is_protected() {
                    v.push(Item::new("file-up", "Import from Zen…", Op::ImportZen).gap());
                }
                v.push(Item::new(
                    "history",
                    "Sidebar before import",
                    Op::BeforeImport,
                ));
                if !self.core.is_isolated() {
                    v.extend(self.updates.entry());
                }
                v.push(Item::new("info", "About Mellow Next", Menu(About)).gap());
            }
            #[cfg(any(windows, target_os = "linux"))]
            WebLinks(review) => v.extend(review.items()),
            Appearance => {
                for (value, glyph) in [
                    ("System", "monitor"),
                    ("Mist", "sun"),
                    ("Rose", "sun"),
                    ("Dusk", "moon"),
                    ("Graphite", "moon"),
                ] {
                    v.push(Item::new(
                        marked(value == pref.appearance, glyph),
                        value,
                        Op::Theme(value.into()),
                    ));
                }
            }
            Provider => {
                for name in mellow_session::search_engines() {
                    v.push(Item::new(
                        marked(name == pref.search, "search"),
                        &name,
                        Op::Search(name.clone()),
                    ));
                }
            }
            Spaces => {
                for (i, sp) in self.open_spaces().into_iter().enumerate() {
                    if self.core.is_isolated() || sp.kind == SpaceKind::Ordinary {
                        v.push(Item::new(
                            marked(self.is_current_space(&sp), workspaces::symbol(&sp, i)),
                            sp.label.clone(),
                            Op::Space(sp),
                        ));
                    }
                }
                if self.core.is_isolated() {
                    v.push(
                        Item::new("lock", "Lock Space", Op::Lock)
                            .gap()
                            .hint("Ctrl Shift L"),
                    );
                    v.push(Item::new("layers", "Back to Spaces", Op::ReturnToSpaces));
                } else {
                    v.extend(self.partition_entries());
                    v.push(Item::new("plus", "New Space", Show(Sheet::NewSpace)).gap());
                }
                v.push(Item::new(
                    "settings-2",
                    "Space settings",
                    Menu(Space(current.clone())),
                ));
            }
            Space(id) => {
                v.push(Item::new(
                    "folder-plus",
                    "New folder",
                    Show(Sheet::NewFolder),
                ));
                v.push(Item::new(
                    "pencil",
                    "Rename Space",
                    Show(Sheet::RenameSpace(id.clone())),
                ));
                v.push(
                    Item::new(
                        "code-xml",
                        "Default engine",
                        Menu(Engine(Edit::SpaceEngine, id.clone())),
                    )
                    .hint(if s.space_engine == "Inherit" {
                        "Global default"
                    } else {
                        &s.space_engine
                    }),
                );
                if *id == s.space_id {
                    v.push(
                        Item::new("shield", "Blocking", Menu(SpaceFilter))
                            .hint(self.space_filter_hint()),
                    );
                    if self.core.is_isolated() {
                        v.push(self.lists_entry());
                    }
                }
                if self.core.is_isolated() {
                    v.push(
                        Item::new("lock", "Lock Space", Op::Lock)
                            .gap()
                            .hint("Ctrl Shift L"),
                    );
                    v.push(Item::new("layers", "Back to Spaces", Op::ReturnToSpaces));
                } else {
                    v.push(Item::new("layers", "Switch Space", Menu(Spaces)).gap());
                }
                if *id != mellow_model::HOME.to_string()
                    && s.spaces.iter().any(|sp| sp.id == *id && sp.empty)
                {
                    v.push(
                        Item::new("trash-2", "Delete empty Space", Op::DeleteSpace(id.clone()))
                            .danger(),
                    );
                }
            }
            ConfirmClose(review) => {
                v.push(Item::new("x", "Cancel", Op::Disabled).hint("Esc"));
                v.push(Item::new("x", "Close tabs", Op::CloseSelected(review.clone())).danger());
            }
            Selected(set) => return self.selected_items(set, false),
            Folders(set) => return self.selected_items(set, true),
            Tab(id) => {
                let Some(row) = self.row(id) else {
                    return vec![Item::new("x", "Close local copy", Op::Close(id.clone()))];
                };
                let essential = s.essentials.iter().any(|r| &r.id == id);
                if row.folder {
                    // The Finder also opens this menu for a folder that a
                    // collapsed parent hides. Expanding shows it, parents too.
                    let folded = self.closed.contains(id)
                        || sidebar::expand_path(&s.rows, id, &mut self.closed.clone());
                    v.push(Item::new(
                        if folded { "folder-open" } else { "folder" },
                        if folded {
                            "Expand folder"
                        } else {
                            "Collapse folder"
                        },
                        Op::ToggleFolder(id.clone()),
                    ));
                    v.push(Item::new(
                        "folder-plus",
                        "New subfolder",
                        Show(Sheet::Subfolder(id.clone())),
                    ));
                } else {
                    if essential {
                        v.push(Item::new(
                            "star",
                            "Move back to tabs",
                            Op::Move(id.clone(), DropTarget::Space, current.clone()),
                        ));
                    } else {
                        v.push(Item::new(
                            "star",
                            "Add to Essentials",
                            Op::Move(id.clone(), DropTarget::Essentials, String::new()),
                        ));
                    }
                    v.push(Item::new(
                        "copy",
                        "Duplicate tab",
                        Op::Visit(row.url.clone(), false),
                    ));
                    let address = self
                        .pages
                        .get(id)
                        .filter(|page| page.document.address_unsaved())
                        .map_or(&row.url, |page| &page.document.url);
                    v.push(Item::new("link", "Copy address", Op::Copy(address.clone())));
                }
                v.push(Item::new("pencil", "Rename", Show(Sheet::Rename(id.clone()))).hint("F2"));
                v.push(Item::new(
                    "folder-input",
                    "Move to…",
                    Menu(Move(id.clone())),
                ));
                if !row.folder {
                    v.push(
                        Item::new(
                            "code-xml",
                            "Rendering engine",
                            Menu(Engine(Edit::TabEngine, id.clone())),
                        )
                        .gap()
                        .hint(if row.tab_engine == "Inherit" {
                            "Space default"
                        } else {
                            &row.tab_engine
                        }),
                    );
                    if !essential {
                        v.push(Item::new(
                            "columns-2",
                            "Split side by side",
                            Show(Sheet::Split(id.clone(), false)),
                        ));
                        v.push(Item::new(
                            "rows-2",
                            "Split top and bottom",
                            Show(Sheet::Split(id.clone(), true)),
                        ));
                        if row.split
                            && let Some(split) = self.core.layout(id.clone())
                        {
                            split_items(&mut v, id, split);
                        }
                    }
                }
                if !row.folder {
                    v.push(self.sound_item(id));
                }
                v.push(
                    Item::new(
                        "x",
                        if row.folder {
                            "Remove folder"
                        } else {
                            "Close tab"
                        },
                        Op::Close(id.clone()),
                    )
                    .gap()
                    .danger(),
                );
            }
            ConfirmMove(m) => {
                v.push(Item::new("x", "Cancel", Op::Disabled));
                if m.available && self.can_move_address(&m.tab, &m.url, &m.revision) {
                    v.push(Item::new(
                        "arrow-up-right",
                        if m.receipt.is_some() {
                            "Finish move"
                        } else {
                            "Move address"
                        },
                        Op::MoveAddress(m.clone()),
                    ));
                }
                if let Some(receipt) = &m.receipt {
                    v.push(
                        Item::new(
                            "square",
                            "Stop move",
                            Op::StopMove(m.tab.clone(), receipt.clone()),
                        )
                        .gap(),
                    );
                }
            }
            Interrupted => {
                for m in &self.interrupted {
                    if let Some(dest) = mellow_address::page(&m.url) {
                        v.push(
                            Item::new(
                                "arrow-up-right",
                                dest.host,
                                Op::ReviewMove(m.tab.clone(), m.target.id.clone()),
                            )
                            .hint(&m.target.label),
                        );
                    }
                }
            }
            Move(id) => {
                for sp in &s.spaces {
                    v.push(Item::new(
                        "layers",
                        &sp.name,
                        Op::Move(id.clone(), DropTarget::Space, sp.id.clone()),
                    ));
                }
                if let Some(row) = self.row(id)
                    && !row.folder
                    && self.can_move_address(id, &row.url, &row.navigation_id)
                {
                    for target in self.core.address_targets() {
                        let (icon, hint) = match target.kind {
                            SpaceKind::Ordinary => ("layers", "Ordinary"),
                            SpaceKind::Isolated => ("box", "Isolated"),
                            SpaceKind::Protected => ("lock", "Protected"),
                        };
                        v.push(
                            Item::new(icon, target.label, Op::ReviewMove(id.clone(), target.id))
                                .hint(hint),
                        );
                    }
                }
                for folder in move_folders(&s.rows, id) {
                    v.push(Item::new(
                        "folder",
                        &folder.title,
                        Op::Move(id.clone(), DropTarget::Inside, folder.id.clone()),
                    ));
                }
                if let Some(row) = self.row(id) {
                    relative_moves(&mut v, row, &s.space_id);
                }
            }
            Engine(action, id) => {
                let selected = match action {
                    Edit::GlobalEngine => &s.global_engine,
                    Edit::SpaceEngine => &s.space_engine,
                    _ => self
                        .row(id)
                        .map(|r| &r.tab_engine)
                        .unwrap_or(&s.space_engine),
                };
                let auto = match action {
                    Edit::GlobalEngine => "Platform default",
                    Edit::SpaceEngine => "Use global default",
                    _ if s.essentials.iter().any(|r| &r.id == id) => "Use global default",
                    _ => "Use Space default",
                };
                let adapters = self.tab_engines();
                for name in ["Inherit", "Chromium", "Gecko", "WebKit", "Ladybird"] {
                    if name == "Ladybird" && !adapters.supports(name) && name != selected {
                        continue;
                    }
                    let choice = if name == "Inherit" { auto } else { name };
                    let mut e = Item::new(
                        marked(name == selected, "globe"),
                        choice,
                        Op::Edit(*action, id.clone(), name.into()),
                    );
                    if name != "Inherit" {
                        e = e.hint(if !adapters.supports(name) {
                            "Other devices"
                        } else if matches!(action, Edit::TabEngine)
                            && self.pages.get(id).is_some_and(|p| p.engine == name)
                        {
                            "In use"
                        } else if name == "Ladybird" {
                            "Alpha"
                        } else {
                            "This device"
                        });
                    }
                    v.push(e);
                }
                if matches!(action, Edit::TabEngine)
                    && let Some((row, source)) = self.comparison_source(id)
                {
                    for (n, engine) in adapters.available().filter(|&e| e != source).enumerate() {
                        let entry = Item::new(
                            "columns-2",
                            format!("Compare with {engine}"),
                            Op::Compare(id.clone(), row.navigation_id.clone(), engine.into()),
                        );
                        v.push(if n == 0 { entry.gap() } else { entry });
                    }
                    let linked = self.comparison_adapters(&row.url);
                    v.push(Item::new(
                        "link-2",
                        "Compare with linked input…",
                        Menu(if linked.available().count() > 2 {
                            LinkedEngines(id.clone(), row.navigation_id.clone())
                        } else {
                            LinkedSetup(id.clone(), row.navigation_id.clone(), linked)
                        }),
                    ));
                } else if matches!(action, Edit::TabEngine) && adapters.available().count() < 2 {
                    v.push(
                        Item::new(
                            "link-2",
                            "Compare with linked input…",
                            Menu(ComparisonUnavailable),
                        )
                        .gap(),
                    );
                }
            }
            SidebarTiming => {
                if let Some(check) = self.core.sidebar_check() {
                    v.push(Item::new(
                        "cloud-sync",
                        check.action,
                        Op::CheckSidebar(!check.active),
                    ));
                    if check.has_readings {
                        v.push(Item::new(
                            "copy",
                            "Copy timing report",
                            Op::CopySidebarReport,
                        ));
                    }
                }
                v.push(Item::new("corner-left-up", "Close", Op::Disabled));
            }
            Sync if self.core.is_isolated() => {
                v.extend(self.review_menu());
                v.push(Item::new("lock", "Lock Space", Op::Lock).hint("Ctrl Shift L"));
                v.push(Item::new("layers", "Back to Spaces", Op::ReturnToSpaces));
            }
            Sync => {
                // The header says that another device uses a newer version.
                if self.core.needs_update() {
                    v.extend(self.updates.entry());
                }
                let can_switch = !self.importing && self.core.can_switch_profile();
                if s.paired {
                    if s.conflicts > 0 {
                        v.extend(self.saved_menus().into_iter().filter(|entry| {
                            matches!(entry.op, Menu(SavedTabs(true) | ReviewEdits(_)))
                        }));
                    }
                    let offline = s.status == "Offline";
                    v.push(Item::new(
                        "cloud",
                        if offline {
                            "Resume sync"
                        } else {
                            "Work offline"
                        },
                        Op::Online(offline),
                    ));
                } else if !self.importing && !can_switch {
                    v.push(Item::new(
                        "cloud-sync",
                        if self.core.has_trial() {
                            "Join sync test"
                        } else {
                            "Import device profile…"
                        },
                        Op::Pair,
                    ));
                }
                use mellow_session::LinkStep;
                if !self.importing
                    && let Ok(link) = self.core.device_link()
                    && link.step != LinkStep::Unavailable
                {
                    let recovery =
                        matches!(link.step, LinkStep::BeforeBackup | LinkStep::BackupCode);
                    let changing =
                        matches!(link.step, LinkStep::ServerEntry | LinkStep::ServerReview);
                    if !recovery && !changing {
                        v.push(Item::new(
                            "link",
                            if s.paired {
                                "Add a device"
                            } else {
                                "Link this device"
                            },
                            Op::LinkDevice,
                        ));
                    }
                    if link.can_change_server || changing {
                        v.push(Item::new(
                            "cloud-sync",
                            "Update server key…",
                            Op::ChangeServer,
                        ));
                    }
                    if recovery || link.step == LinkStep::Linked {
                        v.push(Item::new(
                            "shield-check",
                            "Recovery code…",
                            Op::RecoveryCode,
                        ));
                    }
                    if s.paired {
                        v.push(
                            Item::new("monitor", "Linked devices", Op::ManageDevices(None))
                                .hint("›"),
                        );
                    }
                }
                if can_switch && self.core.can_copy_local_tabs() {
                    v.push(Item::new("hard-drive", "Copy local tabs…", Op::CopyLocal));
                }
                if can_switch {
                    v.push(Item::new(
                        if s.paired { "hard-drive" } else { "cloud" },
                        if s.paired {
                            "Switch to local tabs…"
                        } else {
                            "Switch to synced tabs…"
                        },
                        Menu(SwitchProfile),
                    ));
                }
                if self.core.sidebar_check().is_some() {
                    v.push(Item::new(
                        "monitor",
                        "Check sync timing…",
                        Menu(SidebarTiming),
                    ));
                }
                v.push(Item::new("eye-off", "Hide this session…", Menu(Hide)));
            }
            CheckingDevices(..) => v.push(Item::new("corner-left-up", "Close", Op::Disabled)),
            Devices(list) => {
                for peer in list.iter() {
                    let entry = if peer.current {
                        Item::new("monitor", &peer.title, Op::Copy(peer.id.clone())).hint("Copy ID")
                    } else {
                        Item::new(
                            "link",
                            &peer.title,
                            Menu(RemoveDevice(Box::new(peer.clone()))),
                        )
                        .hint("Remove…")
                    };
                    v.push(entry.note(&peer.detail));
                }
                v.push(Item::new("refresh-cw", "Refresh", Op::ManageDevices(None)).gap());
            }
            RemoveDevice(peer) => {
                v.push(Item::new(
                    "corner-left-up",
                    "Cancel",
                    Op::ManageDevices(None),
                ));
                v.push(
                    Item::new(
                        "trash-2",
                        if peer.recovery {
                            "Remove recovery code"
                        } else {
                            "Remove device"
                        },
                        Op::ManageDevices(Some(peer.clone())),
                    )
                    .danger(),
                );
            }
            DevicesError(_) => v.push(Item::new("refresh-cw", "Refresh", Op::ManageDevices(None))),
            SwitchProfile => {
                v.push(Item::new("corner-left-up", "Cancel", Op::Disabled));
                if !self.has_local_edits() && self.core.can_switch_profile() {
                    v.push(Item::new(
                        if s.paired { "hard-drive" } else { "cloud" },
                        if s.paired {
                            "Use local tabs"
                        } else {
                            "Use synced tabs"
                        },
                        Op::ChangeProfile,
                    ));
                }
            }
            Hide => {
                v.push(Item::new("corner-left-up", "Cancel", Op::Disabled));
                v.push(Item::new("eye-off", "Hide session", Op::Lock).danger());
            }
            Downloads => return self.file_menu(),
            File(ticket) => return self.file_actions(*ticket),
            History => {
                if !self.core.is_protected() {
                    v.push(Item::new("download", "Downloads", Menu(Downloads)).hint("Ctrl J"));
                }
                v.push(Item::new("undo-2", "Reopen closed tab", Op::Reopen).hint("Ctrl Shift T"));
                v.extend(self.saved_menus());
                v.push(
                    Item::new("search", "Search history", Show(Sheet::History))
                        .hint("Ctrl Shift H"),
                );
                // This also clears icons and the download list, so it does
                // not depend on the visits that are still being read.
                v.push(Item::new("trash-2", "Clear history…", Menu(Panel::ClearHistory)).danger());
                for r in self
                    .shown_visits()
                    .into_iter()
                    .flat_map(|visits| visits.suggestions(""))
                {
                    v.push(
                        Item::new("history", &r.title, Op::Visit(r.url.clone(), false))
                            .hint(&r.host),
                    );
                }
            }
            ReviewEdits(choices) => {
                for choice in choices.iter() {
                    v.push(
                        Item::new(
                            "pencil",
                            choice.current.lines().next().unwrap_or_default().to_owned(),
                            Menu(ChooseEdit(Arc::new(choice.clone()))),
                        )
                        .note(format!(
                            "{} · {}",
                            choice.kind,
                            choice.mine.lines().next().unwrap_or_default()
                        )),
                    );
                }
            }
            ChooseEdit(choice) => {
                v.push(Item::new(
                    "check",
                    "Keep current",
                    Op::ResolveEdit(choice.clone(), false),
                ));
                if choice.blocked.is_none() {
                    v.push(Item::new(
                        "undo-2",
                        "Use my change",
                        Op::ResolveEdit(choice.clone(), true),
                    ));
                }
                v.push(Item::new("x", "Cancel", Op::Disabled).hint("Esc").gap());
            }
            SavedTabs(offline) => {
                for tab in self
                    .core
                    .saved_tabs(current.clone())
                    .into_iter()
                    .filter(|tab| tab.offline == *offline)
                {
                    v.push(Item::new("undo-2", tab.title, Op::RestoreTab(tab.token)).note(tab.url));
                }
                if v.is_empty() {
                    v.push(Item::new(
                        "corner-left-up",
                        "Back to history",
                        Menu(History),
                    ));
                }
            }
            Sites => return self.site_options(),
            SiteInterval => return self.site_intervals(),
            ConfirmSites(change) => return change.confirmation(),
            ClearHistory => v.push(Item::new("trash-2", "Clear history", Op::Clear).danger()),
            Keep(url) => return self.keep_spaces(url),
            Destination(offer) => return offer.choices(),
            Page(link, editable, selection, at) => {
                if !link.url.is_empty() {
                    if self.preview.is_some() {
                        v.push(Item::new(
                            "arrow-right",
                            "Open link in Preview",
                            Op::Web(Web::Load(link.url.clone())),
                        ));
                    } else if self.page().is_some_and(|p| !p.document.detached()) {
                        v.push(Item::new(
                            "plus",
                            "Open link in new tab",
                            Op::OpenLink(link.clone(), "Inherit", false),
                        ));
                        v.push(Item::new(
                            "panels-top-left",
                            "Open in background",
                            Op::OpenLink(link.clone(), "Inherit", true),
                        ));
                        let installed = self.tab_engines();
                        if installed.available().count() > 1 {
                            for engine in installed.available() {
                                v.push(Item::new(
                                    "globe",
                                    format!("Open link in {engine}"),
                                    Op::OpenLink(link.clone(), engine, false),
                                ));
                            }
                        }
                    }
                    v.push(Item::new("link", "Copy link", Op::Copy(link.url.clone())));
                }
                if *selection {
                    v.push(Item::new(
                        "copy",
                        "Copy selection",
                        // After a private fill Chromium keeps selected text
                        // inside the renderer. Copy only on explicit request.
                        if self
                            .page()
                            .is_some_and(|p| p.engine == "Chromium" && p.selection.is_empty())
                        {
                            Op::Web(Web::Edit(WebEdit::Copy))
                        } else {
                            Op::Copy(self.page().map(|p| p.selection.clone()).unwrap_or_default())
                        },
                    ));
                }
                if *editable {
                    v.push(Item::new("clipboard", "Paste", Op::Paste));
                    v.push(Item::new(
                        "text-select",
                        "Select all",
                        Op::Web(Web::Edit(WebEdit::SelectAll)),
                    ));
                }
                if self.page().is_some_and(|p| p.back) {
                    v.push(Item::new("arrow-left", "Back", Op::Web(Web::Back)));
                }
                if self.page().is_some_and(|p| p.forward) {
                    v.push(Item::new("arrow-right", "Forward", Op::Web(Web::Forward)));
                }
                v.push(
                    Item::new("rotate-cw", "Reload", Op::Web(Web::Reload { fresh: false }))
                        .hint("Ctrl R"),
                );
                v.push(Item::new("link", "Copy page address", Op::Copy(self.url())));
                v.push(
                    Item::new("search", "Find in page", Show(Sheet::Find))
                        .gap()
                        .hint("Ctrl F"),
                );
                v.push(Item::new("minus", "Zoom out", Op::Zoom(-10)).hint("Ctrl −"));
                v.push(Item::new("plus", "Zoom in", Op::Zoom(10)).hint("Ctrl +"));
                v.push(Item::new("scan", "Reset zoom", Op::ResetZoom).hint("Ctrl 0"));
                if let Some(page) = self.page().filter(|p| p.can_inspect()) {
                    // GTK exposes the inspector's picker inside its frontend,
                    // but has no public API to select a node at a point.
                    v.push(if page.engine == "WebKit" {
                        developer_tools(page).gap()
                    } else {
                        Item::new("mouse-pointer-2", "Inspect", Op::Inspect(Some(*at))).gap()
                    });
                }
            }
            Media(state) => return state.entries(),
            Logins(_) => return self.login_items(),
            Passwords(target) => {
                v.push(Item::new("x", "Cancel", Op::Disabled).hint("Esc"));
                v.push(Item::new(
                    "key-round",
                    "Start sign-in mode",
                    Op::SignIn(target.clone()),
                ));
            }
            Protection => {
                v.extend(self.shield_items());
                if self.page().is_some() {
                    v.push(self.sound_item(&self.active).gap());
                    if let Some(state) = self.media_panel() {
                        v.push(state.entry());
                    }
                    if let Some(panel) = self.password_menu() {
                        v.push(
                            Item::new("key-round", "Password manager", Menu(panel))
                                .hint("Ctrl Shift P"),
                        );
                    }
                }
                if !self.core.is_protected()
                    && self.preview.is_none()
                    && let Some(origin) = self.page().and_then(|page| page.site_origin())
                {
                    v.push(Item::new("link", "Copy origin", Op::Copy(origin)).gap());
                }
                if self.preview.is_none() {
                    v.push(Item::new("info", "About Mellow Next", Menu(About)));
                }
            }
            Blocked => return self.blocked_items(),
            Filters => return self.filter_items(),
            FilterGroup(group) => return self.group_items(group),
            FilterList(id) => return self.list_items(id),
            FilterSites => return self.site_items(),
            SpaceFilter => return self.space_filter_items(),
            CheckList(state) => return state.items(),
            NewList(offer, trusted) => return offer.items(*trusted),
            CookieLists => return blocking::notice::cookie_items(),
            ConfirmStopped(id, url) => {
                v.push(Item::new("x", "Cancel", Op::Disabled).hint("Esc"));
                v.push(
                    Item::new(
                        "triangle-alert",
                        "Open anyway",
                        Op::Filter(blocking::Action::OpenStopped(id.clone(), url.clone())),
                    )
                    .danger(),
                );
            }
            ConfirmUnfiltered(id) => {
                v.push(Item::new("x", "Cancel", Op::Disabled).hint("Esc"));
                v.push(
                    Item::new(
                        "shield-off",
                        "Open without blocking",
                        Op::Filter(blocking::Action::OpenUnfiltered(id.clone())),
                    )
                    .danger(),
                );
            }
            Updates => v.extend(self.updates.items()),
            EngineChecks => match self.checks.state() {
                CheckState::Running => v.push(Item::new("x", "Cancel", Op::CancelChecks)),
                CheckState::Cancelling => {
                    v.push(Item::new("loader-circle", "Cancelling…", Op::Disabled))
                }
                state => {
                    if let Some(report) = self.checks.report() {
                        v.push(Item::new("copy", "Copy results", Op::Copy(report)));
                    }
                    let label = if *state == CheckState::Idle {
                        "Run checks"
                    } else {
                        "Run again"
                    };
                    v.push(Item::new("refresh-cw", label, Op::StartChecks));
                }
            },
            About => {
                if !self.core.is_isolated() && self.preview.is_none() {
                    let check = Item::new("monitor", "Check engines", Menu(EngineChecks));
                    v.push(match self.checks.state() {
                        CheckState::Running => check.hint("Running…"),
                        CheckState::Finished
                            if self.checks.passed() && self.checks.review_renderers() =>
                        {
                            check.hint("Review")
                        }
                        CheckState::Finished if self.checks.passed() => check.hint("Passed"),
                        CheckState::Finished => check.hint("Failed"),
                        _ => check,
                    });
                    v.extend(self.updates.entry());
                }
                let version = mellow_session::build_label();
                v.push(
                    Item::new(
                        "copy",
                        format!("Version {version}"),
                        Op::Copy(format!("Mellow Next {version}")),
                    )
                    .hint("Copy"),
                );
                v.push(Item::new("settings", "Settings", Menu(Settings)));
            }
            LinkedEngines(id, revision) => {
                v.push(Item::new("x", "Cancel", Op::Disabled));
                let Some(row) = self.row(id).filter(|r| r.navigation_id == *revision) else {
                    return v;
                };
                for engines in self.comparison_adapters(&row.url).comparisons() {
                    let names = engines.available().collect::<Vec<_>>().join(" · ");
                    v.push(Item::new(
                        "columns-2",
                        names,
                        Menu(LinkedSetup(id.clone(), revision.clone(), engines)),
                    ));
                }
            }
            LinkedSetup(id, revision, engines) => {
                v.push(Item::new("x", "Cancel", Op::Disabled));
                for (i, name) in engines.available().enumerate() {
                    v.push(Item::new(
                        "mouse-pointer-2",
                        format!("Lead with {name}"),
                        Op::StartComparison(id.clone(), revision.clone(), *engines, i),
                    ));
                }
            }
            LeaveTestPage(step) => {
                v.push(Item::new("x", "Cancel", Op::Disabled));
                v.push(
                    Item::new(
                        if step.forward {
                            "arrow-right"
                        } else {
                            "arrow-left"
                        },
                        if step.forward {
                            "Go forward"
                        } else {
                            "Go back"
                        },
                        Op::Linked(linked::Control::Leave(*step)),
                    )
                    .danger(),
                );
            }
            ReturnToStart(step) => {
                v.push(Item::new("x", "Cancel", Op::Disabled));
                v.push(Item::new(
                    "house",
                    "Return to start",
                    Op::Linked(linked::Control::ConfirmReturn(*step)),
                ));
            }
            DiscardComparison(reset) => {
                v.push(Item::new("x", "Cancel", Op::Disabled));
                v.push(
                    Item::new(
                        "trash-2",
                        "Discard edits",
                        Op::Linked(if *reset {
                            linked::Control::Reset(true)
                        } else {
                            linked::Control::End(true)
                        }),
                    )
                    .danger(),
                );
            }
            ComparisonUnavailable => v.push(Item::new("check", "OK", Op::Disabled)),
            ComparisonModes => {
                let scene = self.linked.as_ref();
                let linked = scene.is_some_and(|scene| scene.linked());
                let mirrors = scene.is_some_and(|scene| scene.mirrors());
                let waits = scene.is_some_and(|scene| scene.waiting());
                for (label, control, on) in [
                    (
                        linked::SEPARATE,
                        linked::Control::Separate,
                        !linked && !waits,
                    ),
                    (linked::FOLLOW, linked::Control::Follow, linked && !mirrors),
                    (linked::MIRROR, linked::Control::Mirror, mirrors),
                ] {
                    let item = Item::new(
                        if on { "circle-dot" } else { "circle" },
                        label,
                        Op::Linked(control),
                    );
                    v.push(if matches!(control, linked::Control::Mirror) {
                        item.hint("Ctrl Shift K")
                    } else {
                        item
                    });
                }
            }
            ConfirmMirror => {
                v.push(Item::new("x", "Cancel", Op::Disabled));
                v.push(Item::new(
                    "mouse-pointer-2",
                    linked::MIRROR,
                    Op::Linked(linked::Control::ConfirmMirror),
                ));
            }
            ConfirmEngine(request) => {
                v.push(Item::new("x", "Cancel", Op::Disabled));
                v.push(Item::new(
                    "refresh-cw",
                    "Switch engine",
                    Op::SwitchEngine(request.clone()),
                ));
            }
            ConfirmRestart(id, at) => {
                v.push(Item::new("x", "Keep waiting", Op::Disabled));
                v.push(
                    Item::new("rotate-cw", "Restart page", Op::Restart(id.clone(), *at)).danger(),
                );
            }
            Discard(id) => v.push(
                Item::new(
                    "trash-2",
                    "Close anyway",
                    Op::Edit(Edit::Close, id.clone(), "".into()),
                )
                .danger(),
            ),
            CloseFolder(id) => v.push(
                Item::new(
                    "trash-2",
                    "Remove folder",
                    Op::Edit(Edit::Close, id.clone(), "".into()),
                )
                .danger(),
            ),
        }
        v
    }

    pub(super) fn header(&self, panel: &Panel) -> (String, String) {
        let s = &self.sidebar;
        let (title, details) = match panel {
            Settings => ("Settings", ""),
            PasswordSettings(screen) => return self.password_settings_header(screen),
            #[cfg(any(windows, target_os = "linux"))]
            Acceleration(saved) => ("Hardware acceleration", page_graphics::details(*saved)),
            #[cfg(target_os = "linux")]
            OptionalEngines(review) => return review.header(),
            EngineChecks => return ("Engine checks".into(), self.checks.summary()),
            Updates => return self.updates.header(),
            #[cfg(any(windows, target_os = "linux"))]
            WebLinks(review) => review.header(),
            Media(state) => return state.header(),
            Logins(_) => return self.login_header(),
            Passwords(target) => ("Password manager", login::help(&target.origin)),
            Sites => return self.site_header(),
            SiteInterval => return self.interval_header(),
            ConfirmSites(change) => return change.header(&self.core),
            SidebarTiming => {
                return match self.core.sidebar_check() {
                    Some(check) => (
                        if check.result.is_empty() {
                            "Sidebar timing".into()
                        } else {
                            check.result
                        },
                        check.detail,
                    ),
                    None => (
                        "Sidebar timing".into(),
                        "This check needs a live connection to a relay that supports it.".into(),
                    ),
                };
            }
            Sync if self.importing => ("Connecting…", ""),
            Sync if self.core.is_isolated() || s.paired => {
                let mut summary = format!(
                    "{} pending · {} past conflicts · Revision {}",
                    s.pending, s.conflicts, s.sequence
                );
                let details = self.core.sync_details();
                if !details.is_empty() {
                    summary.push('\n');
                    summary.push_str(&details);
                }
                if self.core.is_isolated() {
                    summary.push_str("\nVisits in this Space stay on this device. Manage sync outside this Space.");
                } else {
                    summary.push_str("\nNew visits in ordinary Spaces sync to your linked devices. Earlier visits and sign-ins stay on this device.");
                }
                return (s.status.clone(), summary);
            }
            Hide => (
                "Hide this session?",
                "This closes open pages and discards unsaved edits. Your tabs stay in the sidebar. Anyone who can use this device can show the session again.",
            ),
            CheckingDevices(_, title) => (*title, ""),
            Devices(_) => ("Linked devices", ""),
            RemoveDevice(peer) => {
                return (format!("Remove {}?", peer.title), peer.confirmation.clone());
            }
            DevicesError(reason) => ("Linked devices", reason.as_str()),
            SwitchProfile if self.has_local_edits() => (
                "Before switching",
                "Finish downloads, save your edits and close recovery copies in every Space first.",
            ),
            SwitchProfile if s.paired => (
                "Switch to local tabs?",
                "This closes open pages and pauses sync. Pending changes will sync when you switch back. Local tabs stay on this device.",
            ),
            SwitchProfile => (
                "Switch to synced tabs?",
                "This closes open pages and resumes sync. Your local tabs stay in their own profile.",
            ),
            Sync if self.core.can_switch_profile() => (
                "Local tabs",
                "Sync is paused. These tabs, Spaces and site data stay on this device.",
            ),
            Sync if self.has_local_edits() => (
                "Switch profiles?",
                "Connecting closes open pages, including local recovery copies. Save your edits first. Your local tabs stay on this device.",
            ),
            Sync => (
                "Local only",
                "Connecting opens a separate sync profile. Local tabs stay on this device. Use test pages only and avoid signing in.",
            ),
            Spaces => ("Spaces", ""),
            Space(_) => (&*s.space_name, ""),
            ConfirmEngine(request) => {
                let engine = request.engine;
                let message = if matches!(request.change, EngineChange::Go(_)) {
                    format!(
                        "The new address will open in {engine}. The original page will stay in Recovered on this device."
                    )
                } else {
                    format!(
                        "Mellow Next will open the last shared address in {engine} without resubmitting forms. The original page will stay in Recovered on this device."
                    )
                };
                return ("Switch engines?".into(), message);
            }
            LinkedEngines(..) => (
                "Choose engines",
                "Compare the current address on this device. Each engine uses the same sign-ins and site data as your other tabs in that engine.",
            ),
            ComparisonModes => ("What the other panes do", ""),
            ConfirmMirror => (
                "Mirror clicks and typing?",
                "Every pane repeats your clicks and typing, on the accounts you’re signed in to in that engine. Before each click, Mellow checks that the panes show the same thing, and leaves a pane out when they differ. It can miss a difference, so there is no guarantee. Use this only where a wrong click is harmless.",
            ),
            LinkedSetup(_, _, engines) => {
                let names = engines.available().collect::<Vec<_>>().join(" · ");
                #[cfg(all(target_os = "linux", feature = "ladybird-site"))]
                if engines.guide() {
                    return (names, "Ladybird opens only the local test page. In its pane, use the pointer and navigation keys. Typing is disabled.".into());
                }
                #[cfg(all(target_os = "macos", feature = "mac-webkit"))]
                if engines.supports("WebKit") {
                    return (names, "The other panes scroll along, go to the same addresses and make the same cookie choices. WebKit uses temporary site data and only opens pages of the same site.".into());
                }
                let follows = if engines.supports("WebKit") {
                    "The other panes scroll along, go to the same addresses and make the same cookie choices. WebKit leaves the cookie choices to you. Each engine uses the accounts you’re signed in to in that engine."
                } else {
                    "The other panes scroll along, go to the same addresses and make the same cookie choices. Each engine uses the accounts you’re signed in to in that engine."
                };
                return (names, follows.into());
            }
            LeaveTestPage(_) => (
                if self.linked.as_ref().is_some_and(|scene| scene.linked()) {
                    "Leave these pages?"
                } else {
                    "Leave this page?"
                },
                if self.linked.as_ref().is_some_and(|scene| scene.linked()) {
                    "You may lose unsaved edits in every pane."
                } else {
                    "You may lose unsaved edits in this pane. The other pages stay open."
                },
            ),
            ReturnToStart(_) => (
                "Return to the starting page?",
                "Every pane will reopen the starting address. You may lose unsaved edits. Sign-ins and site data stay.",
            ),
            DiscardComparison(reset) => (
                if *reset {
                    "Restart the comparison?"
                } else {
                    "Close the comparison?"
                },
                if *reset {
                    "Every pane will reopen the starting address. You may lose unsaved edits. Sign-ins and site data stay."
                } else {
                    "You may lose unsaved edits in these panes. Sign-ins and site data stay. Your original tabs stay open."
                },
            ),
            ComparisonUnavailable => (
                "Two engines required",
                "Install at least two engines to use linked input on this device.",
            ),
            Engine(Edit::TabEngine, id) => {
                let details = if let Some(page) = self.pages.get(id) {
                    let current = page.engine_label();
                    let preferred = self
                        .row(id)
                        .map(|row| row.requested.as_str())
                        .filter(|name| *name != "Inherit" && *name != page.engine);
                    let status = match preferred {
                        Some(name) => format!("Running in {current}. Requested engine is {name}."),
                        None => format!("Running in {current}."),
                    };
                    format!(
                        "{status} Switching opens a new session without the current sign-ins or page history."
                    )
                } else {
                    "This preference follows the tab to your other devices.".into()
                };
                return ("Rendering engine".into(), details);
            }
            Engine(Edit::GlobalEngine, _) => (
                "Default engine",
                "This sets the default for all Spaces on every device. Tab and Space overrides still take priority.",
            ),
            Engine(..) => (
                "Space engine",
                "Applies to new sessions on devices with this engine. Pages already open keep running.",
            ),
            Appearance => ("Appearance", ""),
            Provider => ("Search engine", ""),
            Downloads => return self.files_header(),
            File(ticket) => return self.file_header(*ticket),
            History => ("History", ""),
            ReviewEdits(_) => (
                "Review conflicts",
                "Choose an item to compare the current version with your change.",
            ),
            ChooseEdit(choice) => {
                return (
                    choice.kind.clone(),
                    choice.blocked.clone().unwrap_or_default(),
                );
            }
            SavedTabs(true) => (
                "Offline addresses",
                "Another device changed the same tab. Choose an address you visited offline to open it in a new tab.",
            ),
            SavedTabs(false) => (
                "Recently closed",
                "Choose a tab to reopen the last address you saw on this device.",
            ),
            ClearHistory if self.syncs_visits() => (
                "Clear history?",
                "Synced visits clear on this device now and on other linked devices when they sync. Earlier visits stored only on other devices stay there. This also clears earlier visits, recently closed tabs, offline addresses, saved site icons and the download list on this device. Downloaded files stay where you saved them. Encrypted copies on the sync server and in backups may remain.",
            ),
            ClearHistory if self.core.is_isolated() => (
                "Clear history?",
                "This clears visits, recently closed tabs, offline addresses, saved site icons and the download list in this Space on this device. Downloaded files stay where you saved them.",
            ),
            ClearHistory => (
                "Clear history?",
                "This clears visits, recently closed tabs, offline addresses, saved site icons and the download list on this device. Downloaded files stay where you saved them.",
            ),
            Selected(set) => return (format!("{} tabs selected", set.picks.len()), String::new()),
            ConfirmClose(review) => return (review.title.clone(), review.detail.clone()),
            Folders(_) => ("Add to folder", ""),
            Move(_) => ("Move to", ""),
            Interrupted => (
                "Unfinished moves",
                "Choose an address to finish or stop its move.",
            ),
            ConfirmMove(m) => {
                let label = &m.target.label;
                let destination = match m.target.kind {
                    SpaceKind::Ordinary => format!("the ordinary Space “{label}”"),
                    SpaceKind::Isolated => format!("the isolated Space “{label}”"),
                    SpaceKind::Protected => label.clone(),
                };
                let stop_note = if m.receipt.is_some() {
                    " Stopping keeps the original tab and any copy already saved."
                } else {
                    ""
                };
                if !m.available || !self.can_move_address(&m.tab, &m.url, &m.revision) {
                    let step = if m.available {
                        "Open the saved address in the original tab."
                    } else {
                        "Unlock the destination Space first."
                    };
                    return (
                        "Move paused".into(),
                        format!(
                            "{step} Then review the move to {destination} again.{stop_note}\n\n{}",
                            m.url
                        ),
                    );
                }
                let warning = if self.core.is_protected() && m.target.kind != SpaceKind::Protected {
                    " Anyone with access to that Space can read the address without this Space’s password."
                } else {
                    ""
                };
                let title = if m.receipt.is_some() {
                    "Finish this move?"
                } else {
                    "Move only the address?"
                };
                return (
                    title.into(),
                    format!(
                        "A new tab in {destination} will save the full address, including any query or fragment.{warning} Sign-ins, page history and unsaved edits stay in this Space. The original tab closes after the new tab is saved.{stop_note}\n\n{}",
                        m.url
                    ),
                );
            }
            Keep(_) => (
                "Choose a Space",
                "Only the address will open in the new tab.",
            ),
            Destination(offer) => return offer.header(),
            ConfirmRestart(..) => (
                "Restart this page?",
                "Mellow Next will reopen the tab’s saved address. Unsaved changes on this page will be lost.",
            ),
            Discard(_) if self.preview.is_some() => (
                "Dismiss Preview?",
                "Any text you entered here will be lost.",
            ),
            Discard(id)
                if self
                    .pages
                    .get(id)
                    .is_some_and(|p| p.document.address_unsaved()) =>
            {
                (
                    "Close this tab?",
                    "Closing this tab will discard the unsaved address and any edits on this page.",
                )
            }
            Discard(_) => (
                "Close this tab?",
                "You entered text on this page. Unsaved changes may be lost.",
            ),
            CloseFolder(_) => (
                "Remove this folder?",
                "Its contents will move to the recovered section of this Space.",
            ),
            Protection => return self.shield_header(),
            Blocked => return self.blocked_header(),
            Filters => return self.filter_header(),
            FilterGroup(group) => return self.group_header(group),
            FilterList(id) => return self.list_header(id),
            FilterSites => return self.site_list_header(),
            SpaceFilter => return self.space_filter_header(),
            CheckList(state) => return state.header(),
            NewList(offer, _) => return offer.header(),
            CookieLists => (
                blocking::notice::COOKIE_TITLE,
                blocking::notice::COOKIE_DETAIL,
            ),
            ConfirmStopped(_, url) => {
                let host = mellow_address::page(url).map_or_else(String::new, |page| page.host);
                return (
                    "Open this dangerous page?".into(),
                    format!(
                        "A malware list says that {host} spreads harmful software or steals passwords. Don’t enter anything there and don’t open files from it. Mellow Next will stop the page again after you restart the browser."
                    ),
                );
            }
            ConfirmUnfiltered(_) => (
                "Open this page without blocking?",
                "Only this page opens, in a temporary session without ad, tracker or malware blocking. You won’t be signed in and nothing is kept. Links, downloads, uploads and permission requests won’t work.",
            ),
            About => (
                "Mellow Next",
                "Experimental browser\nUse synthetic data only. Ordinary Spaces share site data per engine. Each isolated Space keeps its own site data. Check Settings → Site data to see whether it’s kept after you quit or lock a Space. Downloads require confirmation. Camera and microphone access require approval. The device key store protects saved sync credentials. Explicit --profile files and the test host still hold ordinary test keys.\n\nBlocking uses EasyList, EasyPrivacy, the uBlock filters and AdGuard Dutch, with scriptlets from uBlock Origin (GPL-3.0). Icons by Lucide and Feather. See the credits folder for sources and licenses.",
            ),
            _ => ("", ""),
        };
        (title.to_owned(), details.to_owned())
    }
    /// Moves the highlight to the row under the mouse. Returns whether it
    /// moved.
    fn point_at(&mut self, index: usize) -> bool {
        let Some((panel, _)) = &self.menu else {
            return false;
        };
        if matches!(panel, Media(_) | PasswordSettings(_) | Logins(_)) {
            return false;
        }
        let entries = self.items(panel);
        if index >= entries.len() || self.pointer.find(&entries) == Some(index) {
            return false;
        }
        self.pointer.pick(&entries, index);
        true
    }
    pub(super) fn render_menu(&self, window: &Window, cx: &mut Cx) -> AnyElement {
        let p = self.theme;
        let (panel, at) = self.menu.as_ref().unwrap();
        let entries = self.items(panel);
        let (title, detail) = self.header(panel);
        let origin = if matches!(panel, Protection) {
            self.page().and_then(|page| page.site_origin())
        } else {
            None
        };
        let width = match panel {
            EngineChecks | SidebarTiming => 380.,
            History | About | Updates | Interrupted | Downloads | Sites | SiteInterval
            | ConfirmSites(_) | SwitchProfile => 346.,
            Sync if self.sidebar.paired => 346.,
            SavedTabs(_) | Devices(_) | ReviewEdits(_) | ChooseEdit(_) => 396.,
            FilterGroup(_) => 440.,
            Blocked | FilterSites | CheckList(_) | NewList(..) => 396.,
            Filters | FilterList(_) | SpaceFilter | CookieLists => 346.,
            ConfirmStopped(..) | ConfirmUnfiltered(_) => 370.,
            RemoveDevice(_) | CheckingDevices(..) | DevicesError(_) => 346.,
            File(_) => 374.,
            ConfirmMove(_) | ConfirmClose(_) => 370.,
            Page(link, ..) if !link.url.is_empty() => 330.,
            Protection | Destination(_) | LinkedEngines(..) | LinkedSetup(..)
            | LeaveTestPage(_) | ReturnToStart(_) | DiscardComparison(_) | ConfirmMirror => 336.,
            Logins(_) => 410.,
            Media(_) | Passwords(_) | PasswordSettings(_) => 370.,
            #[cfg(any(windows, target_os = "linux"))]
            WebLinks(_) => 358.,
            #[cfg(target_os = "linux")]
            OptionalEngines(_) => 368.,
            _ => 278.,
        };
        let view = window.viewport_size();
        let notes = matches!(
            panel,
            Logins(_)
                | PasswordSettings(_)
                | SavedTabs(_)
                | Devices(_)
                | ReviewEdits(_)
                | Blocked
                | FilterGroup(_)
                | FilterSites
        );
        let row_height = if notes { 50. } else { 32. };
        let height = (entries.len() as f32 * row_height
            + 16.
            + entries.iter().filter(|e| e.line).count() as f32 * 11.
            + if !title.is_empty() { 38. } else { 0. }
            + if matches!(panel, Destination(_))
                || matches!(panel,Page(link,..) if !link.url.is_empty())
            {
                129.
            } else {
                0.
            }
            + match panel {
                Media(state) => origin_height(state.origin()),
                Logins(target) | Passwords(target) => origin_height(&target.origin),
                _ => 0.,
            }
            + origin
                .as_ref()
                .map_or(0., |text| (text.len() as f32 / 32.).ceil() * 18. + 54.)
            + if let ChooseEdit(choice) = panel {
                let rows = |name: &str| {
                    name.lines()
                        .map(|line| (line.chars().count() as f32 / 38.).ceil().max(1.))
                        .sum::<f32>()
                };
                64. + 19. * (rows(&choice.current) + rows(&choice.mine))
            } else {
                0.
            }
            + if detail.is_empty() {
                0.
            } else {
                (detail.len() as f32 / 32.).ceil() * 19. + 25.
            })
        .min(f32::from(view.height) - 18.);
        let left = f32::from(at.x).clamp(9., (f32::from(view.width) - width - 9.).max(9.));
        let top = f32::from(at.y).clamp(9., (f32::from(view.height) - height - 9.).max(9.));
        let mut menu = popup_card(p)
            .id("main-popup")
            // A warning or a choice about blocking is read out as a whole.
            .when(
                blocking::explains(panel) || matches!(panel, Logins(_) | PasswordSettings(_)),
                |menu| {
                    let title = if let Logins(target) = panel {
                        format!("{title}. {}", target.origin)
                    } else {
                        title.clone()
                    };
                    menu.role(Role::Dialog)
                        .aria_label(format!("{title}. {}", detail.replace('\n', " ")))
                },
            )
            .track_scroll(&self.choice_scroll)
            .occlude()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .max_h(px(f32::from(view.height) - top - 8.))
            .overflow_y_scroll()
            .p(px(6.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
        // Keyboard selection counts one header, even when it is empty.
        let mut header = vbox().flex_none();
        if !title.is_empty() {
            header = header.child(
                div()
                    .flex_none()
                    .px(px(10.))
                    .py(px(8.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            );
        }
        if let (Some(origin), Some(page)) = (origin, self.page()) {
            let https = origin.starts_with("https://");
            let transport = if https { "HTTPS" } else { "Unencrypted HTTP" };
            header = header.child(
                div()
                    .flex_none()
                    .mx(px(6.))
                    .mb(px(8.))
                    .p(px(9.))
                    .rounded(px(9.))
                    .bg(p.field)
                    .border_1()
                    .border_color(p.border)
                    .child(
                        hbox()
                            .mb(px(4.))
                            .gap(px(7.))
                            .justify_between()
                            .child(
                                caption(transport, if https { p.sub } else { p.danger })
                                    .flex_none(),
                            )
                            .child(caption(page.engine_label(), p.sub).min_w_0().truncate()),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .line_height(px(18.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.ink)
                            .child(origin),
                    ),
            );
        }
        match panel {
            ChooseEdit(choice) => {
                for (label, name) in [("Current", &choice.current), ("My change", &choice.mine)] {
                    header = header.child(
                        vbox()
                            .flex_none()
                            .px(px(10.))
                            .pb(px(10.))
                            .gap(px(2.))
                            .child(caption(label, p.sub).line_height(px(15.)))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .line_height(px(19.))
                                    .text_color(p.ink)
                                    .child(name.clone()),
                            ),
                    );
                }
                header = header.child(div().mx(px(7.)).my(px(4.)).h(px(1.)).bg(p.line));
            }
            Media(state) => header = header.child(origin_row(state.origin(), p)),
            Logins(target) | Passwords(target) => {
                header = header.child(origin_row(&target.origin, p))
            }
            _ => {}
        }
        if !detail.is_empty() {
            header = header.child(
                div()
                    .flex_none()
                    .px(px(10.))
                    .pb(px(10.))
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(p.sub)
                    .child(detail),
            );
        }
        if let Page(link, ..) = panel
            && !link.url.is_empty()
        {
            header = header.child(keep::address_row("page-link-address", &link.url, p));
        }
        if let Destination(offer) = panel {
            header = header.child(offer.address_row(p));
        }
        menu = menu.child(header);
        let announced = self.announces_choice();
        let pointed = self.pointer.find(&entries);
        for (i, item) in entries.into_iter().enumerate() {
            let color = if item.danger { p.danger } else { p.ink };
            if item.line {
                menu = menu.child(div().flex_none().mx(px(7.)).my(px(5.)).h(px(1.)).bg(p.line));
            }
            // Keep a press bound to the same action if another login
            // arrives between mouse down and mouse up.
            let element_id = match &item.op {
                Op::Password(screen, action) => {
                    ElementId::from(SharedString::from(format!("login-{screen}-{action:?}")))
                }
                _ => ElementId::from(("menu", i)),
            };
            menu = menu.child(
                hbox()
                    .when(
                        matches!(
                            item.op,
                            Op::Password(
                                _,
                                passwords::Action::QuickFill(..) | passwords::Action::Select(_)
                            )
                        ),
                        |row| row.debug_selector(|| "fill-matching-login".into()),
                    )
                    .id(element_id)
                    .w_full()
                    .h(px(row_height))
                    .flex_none()
                    .role(match item.state {
                        Some(State::Switch(_)) => Role::Switch,
                        Some(State::Radio(_)) => Role::RadioButton,
                        None => Role::Button,
                    })
                    .aria_label(item.name())
                    .when_some(item.state, |row, state| {
                        let (State::Switch(on) | State::Radio(on)) = state;
                        row.aria_toggled(on.into())
                    })
                    .when(announced && pointed == Some(i), |row| {
                        row.aria_active_descendant()
                    })
                    .cursor_pointer()
                    .px(px(10.))
                    .rounded(px(7.))
                    .text_color(color)
                    .gap(px(10.))
                    .when(pointed == Some(i), |row| row.bg(p.hover))
                    .hover(|row| row.bg(p.hover))
                    .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                        if *inside && this.point_at(i) {
                            cx.notify();
                        }
                    }))
                    .child(icon(item.glyph, 15.).text_color(if item.danger {
                        p.danger
                    } else {
                        p.sub
                    }))
                    .child(if notes && !item.note.is_empty() {
                        vbox()
                            .flex_1()
                            .min_w_0()
                            .child(ellipsis(item.label).flex_none())
                            .child(caption(item.note, p.sub).w_full().truncate())
                    } else {
                        ellipsis(item.label)
                    })
                    .when(!item.shortcut.is_empty(), |r| {
                        r.child(caption(item.shortcut, p.quiet).max_w(px(125.)).truncate())
                    })
                    .on_click(cx.listener(move |this, _, w, cx| this.run(item.op.clone(), w, cx))),
            );
        }
        let outside = |this: &mut Browser, _: &MouseDownEvent, _: &mut Window, cx: &mut Cx| {
            this.dismiss();
            cx.stop_propagation();
            cx.notify();
        };
        div()
            .id("catch-menu")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(outside))
            .on_mouse_down(MouseButton::Right, cx.listener(outside))
            .child(menu)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::choice::Choice;
    use super::{
        DropTarget, Entry, Op, Session, Sheet, comparable, move_folders, relative_moves,
        split_items,
    };

    #[test]
    fn preview_and_pages_without_an_address_of_their_own_never_open_a_comparison() {
        let address = "https://example.test/";
        let visit = mellow_session::Visit {
            id: "tab".into(),
            url: address.into(),
            navigation_id: "visit".into(),
        };
        use mellow_desktop::document::Document;
        let tab = || Document::new(visit.clone(), "Example".into());
        assert!(comparable(&tab(), address, false));
        // A tab behind an open Preview waits until that is gone.
        assert!(!comparable(&tab(), address, true));
        assert!(!comparable(&tab(), "https://example.test/next", false));
        let mut receipt = tab();
        receipt.private_result = true;
        assert!(!comparable(&receipt, address, false));
        for preview in [true, false] {
            let page = mellow_address::page(address).unwrap();
            assert!(!comparable(&Document::preview(page), address, preview));
        }
    }

    #[test]
    fn enter_never_runs_the_row_that_took_the_place_of_the_highlighted_one() {
        let row = |label: &str, op| Entry::new("", label, op);
        let split = |label: &str, below| row(label, Op::Sheet(Sheet::Split("tab".into(), below)));
        let rename = || row("Rename", Op::Sheet(Sheet::Rename("tab".into())));
        let mute = || row("Mute tab", Op::Mute("tab".into(), true));
        let close = || row("Close tab", Op::Close("tab".into()));
        let before = [
            rename(),
            split("Split side by side", false),
            split("Split top and bottom", true),
            mute(),
            close(),
        ];
        // Another device adds the tab to Essentials, which cannot be split.
        let essential = [rename(), mute(), close()];
        // Another device closes the tab.
        let closed = [row("Close local copy", Op::Close("tab".into()))];
        let highlight = |index| {
            let mut pointer = Choice::default();
            pointer.pick(&before, index);
            pointer
        };
        let runs =
            |pointer: &Choice, list: &[Entry]| pointer.find(list).map(|i| list[i].op.clone());

        // “Mute tab” moves up two rows. It used to leave nothing highlighted
        // while Enter closed the tab.
        let pointer = highlight(3);
        assert!(matches!(runs(&pointer, &before), Some(Op::Mute(..))));
        assert_eq!(pointer.find(&essential), Some(1));
        assert!(matches!(runs(&pointer, &essential), Some(Op::Mute(..))));
        assert!(runs(&pointer, &closed).is_none());

        // “Close tab” takes the place of a split row. Enter waits for a key
        // that highlights it.
        let mut pointer = highlight(2);
        assert!(runs(&pointer, &essential).is_none());
        let down = |i: usize| Some((i + 1) % essential.len());
        assert_eq!(pointer.step(&essential, down), Some(2));
        assert!(matches!(runs(&pointer, &essential), Some(Op::Close(_))));
        assert_eq!(pointer.step(&essential, down), Some(0));

        // The first row is highlighted when a menu opens.
        let pointer = highlight(0);
        assert!(matches!(runs(&pointer, &essential), Some(Op::Sheet(_))));
        assert!(runs(&pointer, &closed).is_none());
        // A menu that opened empty runs nothing until a key picks a row.
        assert!(runs(&Choice::default(), &before).is_none());
    }

    #[test]
    fn enter_does_not_swap_with_a_new_neighbor_after_a_grid_edit() {
        let home = tempfile::tempdir().unwrap();
        let core = Session::desktop(home.path(), None).unwrap();
        let tab = |url: &str| core.open_url(String::new(), url.into()).unwrap().id;
        let a = tab("https://example.test/a");
        let b = tab("https://example.test/b");
        let c = tab("https://example.test/c");
        core.split_tabs(a.clone(), b.clone(), false).unwrap();
        core.split_tabs(b.clone(), c.clone(), true).unwrap();

        let shown = core.layout(a.clone()).unwrap();
        let mut before = Vec::new();
        split_items(&mut before, &a, shown.clone());
        let mut pointer = Choice::default();
        pointer.pick(&before, 0);
        assert!(matches!(
            pointer.op(&before),
            Op::SwapPane { grid, expected, tab }
                if grid == shown.grid_id && expected == shown.revision && tab == a
        ));

        // A peer swaps B and C. The menu for A still says “Swap with next pane”.
        core.swap_pane(shown.grid_id, shown.revision, b).unwrap();
        let changed = core.layout(a.clone()).unwrap();
        assert_eq!(changed.panes[1].tab, c);
        let mut after = Vec::new();
        split_items(&mut after, &a, changed);
        assert_eq!(before[0].label, after[0].label);
        assert_eq!(pointer.find(&after), None);
        pointer.pick(&after, 0);
        assert_eq!(pointer.find(&after), Some(0));
    }

    #[test]
    fn only_a_larger_split_needs_two_removal_choices() {
        let home = tempfile::tempdir().unwrap();
        let core = Session::desktop(home.path(), None).unwrap();
        let tab = |url: &str| core.open_url(String::new(), url.into()).unwrap().id;
        let a = tab("https://example.test/a");
        let b = tab("https://example.test/b");
        let c = tab("https://example.test/c");
        core.split_tabs(a.clone(), b.clone(), false).unwrap();
        let entries = || {
            let mut items = Vec::new();
            split_items(&mut items, &b, core.layout(b.clone()).unwrap());
            items
        };
        let pair = entries();
        assert_eq!(pair.len(), 2);
        assert!(matches!(&pair[0].op, Op::SwapPane { tab, .. } if tab == &b));
        assert!(matches!(pair[1].op, Op::Unsplit { only: None, .. }));
        core.split_tabs(b.clone(), c, true).unwrap();
        let multi = entries();
        assert_eq!(multi.len(), 3);
        let Op::Unsplit {
            grid,
            expected,
            only: Some(tab),
        } = multi[1].op.clone()
        else {
            panic!("Missing tab action");
        };
        assert_eq!(tab, b);
        assert!(matches!(multi[2].op, Op::Unsplit { only: None, .. }));
        core.detach_pane(grid, expected, tab).unwrap();
        assert!(core.layout(b).is_none());
        assert_eq!(core.layout(a).unwrap().panes.len(), 2);
    }

    #[test]
    fn relative_moves_do_not_follow_a_tab_into_another_folder() {
        let home = tempfile::tempdir().unwrap();
        let core = Session::desktop(home.path(), None).unwrap();
        let folder = |name: &str| {
            core.folder_with_tabs(String::new(), String::new(), name.into(), vec![])
                .unwrap()
        };
        let first = folder("First");
        let second = folder("Second");
        let tab = core
            .open_url(String::new(), "https://example.test/".into())
            .unwrap()
            .id;
        let entries = || {
            let side = core.sidebar();
            let mut items = Vec::new();
            relative_moves(
                &mut items,
                side.rows.iter().find(|r| r.id == tab).unwrap(),
                &side.space_id,
            );
            items
        };
        core.relocate(tab.clone(), DropTarget::Inside, first)
            .unwrap();
        let before = entries();
        core.relocate(tab.clone(), DropTarget::Inside, second)
            .unwrap();
        let after = entries();
        assert_eq!(before.len(), 3);
        assert_eq!(after.len(), 3);
        for (index, item) in before.iter().enumerate() {
            let mut pointer = Choice::default();
            pointer.pick(&before, index);
            assert_eq!(pointer.find(&after), None);

            // A click can still arrive from the previous frame.
            let Op::Relative(action, id, position, space) = &item.op else {
                unreachable!()
            };
            assert!(matches!(
                core.move_relative(*action, id.clone(), position.clone(), space.clone()),
                Err(mellow_session::LabError::Changed)
            ));
        }
        let Op::Relative(action, id, position, space) = &after[2].op else {
            unreachable!()
        };
        core.move_relative(*action, id.clone(), position.clone(), space.clone())
            .unwrap();
        assert_eq!(entries().len(), 2);
    }

    #[test]
    fn move_picker_skips_only_the_selected_subtree() {
        let home = tempfile::tempdir().unwrap();
        let core = Session::desktop(home.path(), None).unwrap();
        let space = core.workspace(String::new()).space_id;
        let folder = |parent: &str, name: &str| {
            core.folder_with_tabs(space.clone(), parent.into(), name.into(), vec![])
                .unwrap()
        };
        let work = folder("", "Work");
        let project = folder(&work, "Project");
        let docs = folder(&project, "Docs");
        let drafts = folder(&docs, "Drafts");
        let sibling = folder(&work, "Other");
        folder(&sibling, "Notes");
        let personal = folder("", "Personal");
        folder(&personal, "Trips");
        let page = core
            .open_url(space, "https://example.test/".into())
            .unwrap()
            .id;
        core.relocate(page.clone(), DropTarget::Inside, drafts.clone())
            .unwrap();

        let side = core.workspace(String::new());
        let choices = |id: &str| {
            move_folders(&side.rows, id)
                .map(|r| r.title.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            choices(&project),
            ["Work", "Other", "Notes", "Personal", "Trips"]
        );
        assert_eq!(choices(&work), ["Personal", "Trips"]);
        let all = [
            "Work", "Project", "Docs", "Drafts", "Other", "Notes", "Personal", "Trips",
        ];
        assert_eq!(choices(&page), all);
        assert_eq!(choices("outside-the-tree"), all);
        assert!(
            core.relocate(project.clone(), DropTarget::Inside, drafts)
                .is_err()
        );
        core.relocate(project, DropTarget::Inside, sibling).unwrap();
    }
}
