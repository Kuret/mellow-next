use super::*;
#[derive(Clone, Debug)]
pub(super) enum Sheet {
    New,
    Go,
    Rename(String),
    NewFolder,
    NewSpace,
    RenameSpace(String),
    Split(String, bool),
    Find,
}
#[derive(Clone, Debug)]
pub(super) enum Panel {
    App,
    Settings,
    Appearance,
    Provider,
    Sync,
    Spaces,
    History,
    Tab(String),
    Move(String),
    Space(String),
    Engine(Edit, String),
    Page(String, bool, bool),
    Protection,
    About,
    ClearHistory,
    Hide,
    Discard(String),
    ConfirmEngine(String, String),
    CloseFolder(String),
}
#[derive(Clone, Debug)]
pub(super) enum Op {
    Menu(Panel),
    Sheet(Sheet),
    Select(String),
    Switch(String, String),
    Close(String),
    Retry(String),
    Reopen,
    Visit(String, bool),
    Submit,
    NewHome,
    Copy(String),
    Paste,
    Web(Web),
    Edit(Edit, String, String),
    SwitchEngine(String, String),
    Compare(String, String, String),
    Move(String, DropTarget, String),
    Compact,
    Flip,
    Wallpaper,
    Theme(String),
    Search(String),
    Remember,
    Clear,
    Space(String),
    DeleteSpace(String),
    ToggleFolder(String),
    Pair,
    Online(bool),
    Lock,
    Fullscreen,
    Minimize,
    ZoomWindow,
    Exit,
    Split(String, String, bool),
    FindNext(bool),
    ResetZoom,
    Zoom(i16),
    Disabled,
}

#[derive(Clone)]
pub(super) struct Entry {
    pub glyph: &'static str,
    pub label: String,
    pub note: String,
    pub shortcut: String,
    pub op: Op,
    pub line: bool,
    pub danger: bool,
}
impl Entry {
    pub fn new(glyph: &'static str, label: impl Into<String>, op: Op) -> Self {
        Self {
            glyph,
            label: label.into(),
            note: String::new(),
            shortcut: String::new(),
            op,
            line: false,
            danger: false,
        }
    }
    pub fn hint(mut self, k: impl Into<String>) -> Self {
        self.shortcut = k.into();
        if cfg!(target_os = "macos") && self.shortcut.starts_with("Ctrl ") {
            self.shortcut = self.shortcut.replacen("Ctrl ", "⌘ ", 1);
        }
        self
    }
    pub fn note(mut self, detail: impl Into<String>) -> Self {
        self.note = detail.into();
        self
    }
    pub fn gap(mut self) -> Self {
        self.line = true;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

impl Browser {
    fn set_tab_engine(&mut self, id: String, value: String, confirmed: bool, at: Pos, cx: &mut Cx) {
        let Some(row) = self.row(&id) else { return };
        let adapters = Adapters::installed();
        let essential = self.sidebar.essentials.iter().any(|r| r.id == id);
        let desired = if value != "Inherit" {
            &value
        } else if !essential && self.sidebar.space_engine != "Inherit" {
            &self.sidebar.space_engine
        } else {
            &self.sidebar.global_engine
        };
        let effective = adapters.resolve(desired);
        if !confirmed
            && self
                .pages
                .get(&id)
                .is_some_and(|p| p.visible && p.engine != effective && p.needs_recovery())
        {
            self.popup(Panel::ConfirmEngine(id, value), at);
            return;
        }
        let was_live = self.pages.get(&id).is_some_and(|p| p.visible);
        if row.tab_engine != value
            && let Err(e) = self.core.perform(Edit::TabEngine, id.clone(), value)
        {
            self.tell(e.to_string());
            return;
        }
        self.update_side(cx);
        // Only this explicit local gesture may replace an existing renderer.
        // Changes to defaults and remote edits apply on a later cold load.
        if was_live {
            if let Some(row) = self.row(&id).cloned()
                && let Some(page) = self.pages.get_mut(&id)
            {
                if page.crashed() {
                    let new = Page::open(&row, page.bounds, self.scale);
                    page.retire(cx);
                    *page = new;
                } else {
                    page.begin_switch(&row, self.scale, cx);
                }
            }
        } else if self
            .pages
            .get(&id)
            .is_some_and(|p| p.engine != effective && !p.needs_recovery())
        {
            self.retire(&id, cx);
        }
        if let Some(row) = self.row(&id)
            && row.requested != "Inherit"
            && row.requested != effective
        {
            self.tell(format!(
                "{} is unavailable here. This tab will use {effective}.",
                row.requested
            ));
        }
    }

    fn pair(&mut self, cx: &mut Cx) {
        if self.importing || self.sidebar.locked || self.sidebar.paired {
            return;
        }
        self.dismiss();
        self.importing = true;
        let trial = self.core.has_trial();
        let selection = (!trial).then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Import device profile".into()),
            })
        });
        let session = self.core.clone();
        let worker = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = async move {
                let Some(selection) = selection else {
                    return worker
                        .spawn(async move { Ok(Some(session.join_trial()?)) })
                        .await;
                };
                let Some(path) = selection.await??.and_then(|mut items| items.pop()) else {
                    return Ok::<_, anyhow::Error>(None);
                };
                worker
                    .spawn(async move { session.import_file(&path).map(Some) })
                    .await
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                this.importing = false;
                match result {
                    Ok(Some(core)) => {
                        this.drop_all(cx);
                        let old = std::mem::replace(&mut this.core, core);
                        cx.background_executor()
                            .spawn(async move { drop(old) })
                            .detach();
                        this.prefs = this.core.preferences();
                        this.sidebar = this.core.workspace(this.prefs.space_id.clone());
                        this.update_side(cx);
                        this.tell("Device connected.");
                    }
                    Ok(None) => {}
                    Err(_) if trial => {
                        this.tell("Couldn’t join the test. Check Tailscale and try again.")
                    }
                    Err(_) => this.tell("Couldn’t import this device profile."),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn run(&mut self, op: Op, w: &mut Window, cx: &mut Cx) {
        let at = self
            .menu
            .as_ref()
            .map(|(_, point)| *point)
            .unwrap_or_else(|| w.mouse_position());
        self.focus.focus(w, cx);
        self.menu = None;
        cx.stop_propagation();
        if (self.sidebar.locked || self.importing)
            && !matches!(
                op,
                Op::Lock | Op::Minimize | Op::ZoomWindow | Op::Exit | Op::Fullscreen
            )
        {
            return;
        }
        match op {
            Op::Sheet(kind) => self.show_editor(kind, w, cx),
            Op::Menu(panel) => self.popup(panel, at),
            Op::Select(id) => self.select(id, cx),
            Op::Switch(space, id) => {
                if self.sidebar.space_id != space {
                    self.switch_space(space, cx);
                }
                self.reveal(&id);
                self.select(id, cx);
            }
            Op::Visit(url, background) => {
                self.dismiss();
                self.open(url, background, cx);
            }
            Op::Submit => self.submit(w, cx),
            Op::NewHome => {
                self.active.clear();
                self.layout = None;
                self.saved();
            }
            Op::Retry(id) => {
                if self.pages.get(&id).is_some_and(|p| p.crashed()) {
                    self.retire(&id, cx);
                    self.select(id, cx);
                } else if let Some(p) = self.pages.get_mut(&id) {
                    p.action(Web::Reload { fresh: false });
                }
            }
            Op::Close(id) => {
                if self.row(&id).is_some_and(|r| r.folder)
                    && !self.sidebar.rows.iter().any(|r| r.parent_id == id)
                {
                    self.close(&id, cx)
                } else if self.row(&id).is_some_and(|r| r.folder) {
                    self.popup(Panel::CloseFolder(id), at);
                } else if self.pages.get(&id).is_some_and(|p| p.document.dirty) {
                    self.popup(Panel::Discard(id), at);
                } else {
                    self.close(&id, cx);
                }
            }
            Op::Edit(Edit::Close, id, _) => self.close(&id, cx),
            Op::Reopen => match self.core.reopen(self.sidebar.space_id.clone()) {
                Ok(v) => {
                    self.update_side(cx);
                    self.reveal(&v.id);
                    self.select(v.id, cx);
                }
                Err(e) => self.tell(e.to_string()),
            },
            Op::Copy(text) => {
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    self.tell("Copied to clipboard.");
                }
            }
            Op::Paste => self.paste_page(cx),
            Op::Web(Web::Reload { .. }) if self.page().is_none_or(|p| p.crashed()) => {
                let id = self.active.clone();
                self.retire(&id, cx);
                self.select(id, cx);
            }
            Op::Web(action) => self.web(action),
            Op::Edit(Edit::TabEngine, id, value) => self.set_tab_engine(id, value, false, at, cx),
            Op::SwitchEngine(id, value) => self.set_tab_engine(id, value, true, at, cx),
            Op::Edit(action, id, value) => {
                if let Err(e) = self.core.perform(action, id, value) {
                    self.tell(e.to_string());
                }
                self.update_side(cx);
            }
            Op::Move(id, kind, anchor) => {
                if let Err(e) = self.core.relocate(id, kind, anchor) {
                    self.tell(e.to_string());
                }
                self.update_side(cx);
            }
            Op::Compact => {
                self.prefs.compact = !self.prefs.compact;
                self.peek = false;
                self.edge = None;
                self.outlet = None;
                self.saved();
            }
            Op::Flip => {
                self.prefs.right_side = !self.prefs.right_side;
                self.saved();
            }
            Op::Wallpaper => {
                self.prefs.wallpaper = !self.prefs.wallpaper;
                self.saved();
            }
            Op::Theme(t) => {
                self.prefs.appearance = t;
                self.saved();
            }
            Op::Search(t) => {
                self.prefs.search = t;
                self.saved();
            }
            Op::Remember => {
                self.prefs.remember_history = !self.prefs.remember_history;
                self.saved();
            }
            Op::Clear => match self.core.clear_history() {
                Ok(()) => {
                    self.tell("Cleared recent pages and recently closed tabs on this device.")
                }
                Err(e) => self.tell(e.to_string()),
            },
            Op::Space(id) => self.switch_space(id, cx),
            Op::DeleteSpace(id) => {
                if let Err(e) = self.core.remove_space(id) {
                    self.tell(e.to_string());
                }
                self.update_side(cx);
            }
            Op::ToggleFolder(id) => {
                if !self.closed.remove(&id) {
                    self.closed.insert(id);
                }
            }
            Op::Pair => self.pair(cx),
            Op::Online(online) => self.core.set_online(online),
            Op::Lock => {
                if self.importing {
                    return;
                }
                let locked = self.sidebar.locked;
                let result = if locked {
                    self.core.unlock()
                } else {
                    self.core.lock()
                };
                if let Err(e) = result {
                    self.tell(e.to_string());
                    return;
                }
                if locked {
                    self.prefs = self.core.preferences();
                    self.sidebar = self.core.workspace(self.prefs.space_id.clone());
                }
                self.update_side(cx);
            }
            Op::Fullscreen => {
                self.peek = false;
                w.toggle_fullscreen();
            }
            Op::Minimize => w.minimize_window(),
            Op::ZoomWindow => w.zoom_window(),
            Op::Exit => w.remove_window(),
            Op::Compare(id, navigation_id, engine) => {
                if self
                    .comparison(&id)
                    .is_some_and(|(r, e)| r.navigation_id == navigation_id && e == engine)
                {
                    match self.core.compare_tab(id, navigation_id, engine, false) {
                        Ok(tab) => {
                            self.update_side(cx);
                            self.reveal(&tab.id);
                            self.select(tab.id, cx);
                        }
                        Err(e) => self.tell(e.to_string()),
                    }
                }
            }
            Op::Split(a, b, vertical) => {
                self.dismiss();
                match self.core.split_tabs(a.clone(), b, vertical) {
                    Ok(()) => {
                        self.update_side(cx);
                        self.select(a, cx);
                    }
                    Err(e) => self.tell(e.to_string()),
                }
            }
            Op::FindNext(forward) => self.web(Web::Find {
                text: self.field.line.text().to_owned(),
                forward,
                next: true,
            }),
            Op::ResetZoom => self.web(Web::Zoom(100)),
            Op::Zoom(delta) => {
                if let Some(page) = self.page_mut() {
                    let n = (page.zoom as i16 + delta).clamp(25, 400) as u16;
                    page.action(Web::Zoom(n));
                    self.tell(format!("Zoom {n}%"));
                }
            }
            Op::Disabled => {}
        }
        cx.notify();
    }
    fn reveal(&mut self, id: &str) {
        let mut current = id.to_owned();
        while let Some(row) = self.row(&current) {
            current = row.parent_id.clone();
            if current.is_empty() {
                break;
            }
            self.closed.remove(&current);
        }
    }
}
