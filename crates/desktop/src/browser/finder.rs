use super::*;
use mellow_session::{LabError, PreparedNewTab, RenameTicket};

enum FieldWrite {
    Rename(Arc<RenameTicket>, String),
    NewTab(String, PreparedNewTab),
}

impl FieldWrite {
    fn save(self) -> Result<Option<(String, Visit)>, LabError> {
        match self {
            Self::Rename(ticket, title) => ticket.save(title).map(|()| None),
            Self::NewTab(space, edit) => edit.save().map(|visit| Some((space, visit))),
        }
    }
}

/// One command per folder, in sidebar order. The rows hold the whole tree of
/// the Space on screen, so folders below a collapsed one are included and no
/// other Space can add a name. Different parents may reuse a folder name: the
/// note tells those apart, and the action carries the folder's id.
fn folder_commands(rows: &[Row]) -> Vec<Entry> {
    let mut parents: Vec<&str> = vec![];
    rows.iter()
        .filter(|row| row.folder)
        .map(|row| {
            parents.truncate(row.depth as usize);
            let place = if !parents.is_empty() {
                format!("In {}", parents.join(" › "))
            } else if row.recovered {
                "Recovered".into()
            } else {
                String::new()
            };
            parents.push(&row.title);
            Entry::new(
                "folder",
                format!("Folder menu · {}", row.title),
                Op::Menu(Panel::Tab(row.id.clone())),
            )
            .note(place)
        })
        .collect()
}

impl Browser {
    pub(super) fn show_editor(&mut self, kind: Sheet, w: &mut Window, cx: &mut Cx) {
        // A native Gecko surface can commit on loss of seat focus before
        // chrome's control message arrives. Finish in the original editor
        // first so both engines keep exactly what is visible when leaving.
        if self.page_preedit().is_some() && self.accepts_typing(w) {
            self.composition.abandon(None);
            self.compose_page(Web::FinishComposition, w, cx);
        }
        if matches!(kind, Sheet::Rules) && self.filters().is_none() {
            self.tell("Couldn’t read your rules.");
            return;
        }
        let mut rename = None;
        let initial = match &kind {
            Sheet::PasswordAccount(prior) => {
                let Some(initial) = self.account_edit(*prior) else {
                    return;
                };
                initial
            }
            Sheet::Go => self.url(),
            Sheet::Rename(id) | Sheet::RenameSpace(id) => {
                match self
                    .core
                    .rename_field(matches!(&kind, Sheet::RenameSpace(_)), id)
                {
                    Ok((ticket, name)) => {
                        rename = Some(ticket);
                        name
                    }
                    Err(error) => {
                        self.tell(error.to_string());
                        return;
                    }
                }
            }
            _ => String::new(),
        };
        let mut split = None;
        if let Sheet::Split(id, _) = &kind {
            split = selection::SplitFrom::seen(&self.core, &self.sidebar, id);
            if split.is_none() {
                self.tell(mellow_session::LabError::Changed.to_string());
                return;
            }
        }
        self.dismiss();
        self.field.rename = rename;
        self.field.split = split;
        if matches!(kind, Sheet::New) && self.preview.is_none() {
            self.field.new_tab_space = Some(self.sidebar.space_id.clone());
        }
        self.editing = Some(kind);
        self.field.line = Line::new(&initial);
        if matches!(self.editing, Some(Sheet::Rules)) {
            self.open_rules();
        }
        self.field.tab = self.active.clone();
        self.peek = false;
        self.focus.focus(w, cx);
        self.changed(w, cx);
    }
    pub(super) fn choices(&self) -> Vec<Entry> {
        if self.preview.is_some() || self.field.saving {
            return vec![];
        }
        let Some(kind) = &self.editing else {
            return vec![];
        };
        let query = self.field.line.text().trim();
        if matches!(kind, Sheet::NewIsolated) {
            return vec![
                Entry::new("box", "Create without password", Op::Submit)
                    .note("Anyone with the ordinary profile can open it."),
                Entry::new("key-round", "Set password…", Op::Protected(None))
                    .note("Hides the Space name and requires a password to unlock."),
            ];
        }
        if let Sheet::Split(first, stacked) = kind {
            return self
                .sidebar
                .rows
                .iter()
                .filter(|r| !r.folder && !r.split && &r.id != first)
                .filter(|r| {
                    format!("{} {}", r.title, r.url)
                        .to_lowercase()
                        .contains(&query.to_lowercase())
                })
                .take(80)
                .map(|r| {
                    Entry::new(
                        if *stacked { "rows-2" } else { "columns-2" },
                        &r.title,
                        Op::Split(first.clone(), mellow_session::TabPick::from(r), *stacked),
                    )
                    .note(&r.host)
                })
                .collect();
        }
        if matches!(kind, Sheet::History) {
            return self
                .shown_visits()
                .map(|visits| visits.rows(query, &jiff::Zoned::now()))
                .unwrap_or_default();
        }
        if !matches!(kind, Sheet::Go | Sheet::New) {
            return vec![];
        }
        if let Some(cmd) = query.strip_prefix('>') {
            let cmd = cmd.trim().to_lowercase();
            return self
                .items(&Panel::App)
                .into_iter()
                .chain([
                    Entry::new("search", "Search history", Op::Sheet(Sheet::History))
                        .hint("Ctrl Shift H"),
                ])
                .chain(self.row(&self.active).into_iter().flat_map(|row| {
                    [
                        Entry::new(
                            "arrow-up-right",
                            "Move to…",
                            Op::Menu(Panel::Move(row.id.clone())),
                        ),
                        Entry::new(
                            "panels-top-left",
                            "Tab menu",
                            Op::Menu(Panel::Tab(row.id.clone())),
                        )
                        .hint("Shift F10"),
                    ]
                }))
                .chain(self.items(&Panel::Sync).into_iter().filter(|entry| {
                    matches!(
                        entry.op,
                        Op::Online(_)
                            | Op::LinkDevice
                            | Op::ChangeServer
                            | Op::RecoveryCode
                            | Op::CopyLocal
                            | Op::ManageDevices(None)
                            | Op::Menu(Panel::SwitchProfile | Panel::SidebarTiming)
                    )
                }))
                .chain(self.saved_menus())
                .chain(self.partition_entries())
                .chain(self.items(&Panel::Settings))
                .chain(self.blocking_commands())
                .chain(
                    self.items(&Panel::About)
                        .into_iter()
                        .filter(|e| matches!(e.op, Op::Menu(Panel::EngineChecks) | Op::Copy(_))),
                )
                .chain(
                    self.items(&Panel::Protection).into_iter().filter(|e| {
                        matches!(e.op, Op::Menu(Panel::Passwords(_) | Panel::Logins(_)))
                    }),
                )
                .chain(self.recovered().into_iter().map(|(id, page)| {
                    Entry::new(
                        "hard-drive",
                        if page.document.was_replaced() && !page.needs_recovery() {
                            format!("Previous page · {}", page.document.title)
                        } else {
                            format!("Recovered · {}", page.document.title)
                        },
                        Op::Select(id.clone()),
                    )
                    .note("On this device")
                }))
                .chain(folder_commands(&self.sidebar.rows))
                .filter(|e| e.label.to_lowercase().contains(&cmd))
                .take(80)
                .collect();
        }
        let mut out = vec![];
        if let Some(target) = mellow_address::resolve(query, &self.prefs.search) {
            let mut action = if target.search {
                Entry::new("search", query, Op::Submit)
                    .note(format!("Search {}", self.prefs.search))
            } else {
                Entry::new("arrow-up-right", &target.url, Op::Submit).note("Open address")
            };
            action.shortcut = "Enter".into();
            out.push(action);
        }
        let mut seen = HashSet::new();
        for m in self.core.find_tabs(
            self.field
                .new_tab_space
                .as_ref()
                .unwrap_or(&self.sidebar.space_id)
                .clone(),
            query.into(),
            6,
        ) {
            if m.id == self.active {
                continue;
            }
            seen.insert(m.url);
            out.push(
                Entry::new(
                    if m.essential {
                        "star"
                    } else {
                        "panels-top-left"
                    },
                    m.title,
                    Op::Switch(m.space_id, m.id),
                )
                .note(format!("{} · {}", m.space_name, m.host))
                .hint("Switch"),
            );
        }
        for page in self
            .shown_visits()
            .into_iter()
            .flat_map(|visits| visits.suggestions(query))
        {
            if out.len() >= 7 {
                break;
            }
            if !seen.contains(&page.url) {
                out.push(
                    Entry::new("history", &page.title, Op::Visit(page.url.clone(), false))
                        .note(&page.host),
                );
            }
        }
        out.truncate(7);
        out
    }

    // Both a typed address and a recent visit can create a tab from this editor.
    // Keep the text available on failure, including when a peer removed the Space.
    pub(super) fn submit_new_tab(
        &mut self,
        space: String,
        url: String,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.core.is_isolated() {
            match self.core.open_url(space.clone(), url) {
                Ok(visit) => self.open_from_editor(space, visit, cx),
                Err(error) => self.tell(error.to_string()),
            }
            w.notify_text_input_changed(&self.focus);
            cx.notify();
            return;
        }
        let write = self
            .core
            .prepare_ordinary_new_tab(space.clone(), url)
            .map(|edit| FieldWrite::NewTab(space, edit));
        self.save_field(write, w, cx);
    }

    fn open_from_editor(&mut self, space: String, visit: Visit, cx: &mut Cx) {
        self.dismiss();
        if space != self.sidebar.space_id {
            self.switch_space(space, cx);
        } else {
            self.update_side(cx);
        }
        self.select(visit.id, cx);
    }

    pub(super) fn submit(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(kind) = self.editing.clone() else {
            return;
        };
        let text = self.field.line.text().trim().to_owned();
        if text.is_empty() {
            if matches!(kind, Sheet::NewIsolated) {
                self.tell("Enter a name for this Space.");
                cx.notify();
            }
            return;
        }
        let result = match kind {
            Sheet::LoginInput(kind) => {
                self.submit_login_input(kind, text, w);
                cx.notify();
                return;
            }
            Sheet::PasswordAccount(prior) => {
                self.submit_account(prior, text, w.mouse_position());
                cx.notify();
                return;
            }
            Sheet::New | Sheet::Go => {
                if text.starts_with('>') {
                    // An unmatched local command must never turn into a web search.
                    return;
                }
                let Some(dest) = mellow_address::resolve(&text, &self.prefs.search) else {
                    self.tell("Enter an HTTP or HTTPS address, or a search.");
                    cx.notify();
                    return;
                };
                if let Some(space) = self.field.new_tab_space.clone() {
                    self.submit_new_tab(space, dest.url, w, cx);
                    return;
                }
                let replace = matches!(kind, Sheet::Go) && self.field.over(&self.active);
                if self.preview.is_some() {
                    self.dismiss();
                    if self.page().is_some_and(|p| p.stalled().is_some()) {
                        self.tell("This page isn’t responding. Mellow Next will keep waiting.");
                    } else if self.page().is_some_and(|p| p.crashed()) {
                        self.preview_reload(dest.url, cx);
                    } else {
                        self.web(Web::Load(dest.url));
                    }
                } else if replace
                    && self
                        .page()
                        .is_some_and(|p| !p.crashed() && !p.document.detached())
                {
                    self.dismiss();
                    self.load_in_tab(
                        self.active.clone(),
                        Web::Load(dest.url),
                        w.mouse_position(),
                        cx,
                    );
                } else if replace && let Some(row) = self.row(&self.active) {
                    match self
                        .core
                        .navigate(row.id.clone(), row.navigation_id.clone(), dest.url)
                    {
                        Ok(visit) => {
                            self.dismiss();
                            self.retire(&visit.id, cx);
                            self.update_side(cx);
                            self.select(visit.id, cx);
                        }
                        Err(e) => self.tell(e.to_string()),
                    }
                } else {
                    self.submit_new_tab(self.sidebar.space_id.clone(), dest.url, w, cx);
                    return;
                }
                w.notify_text_input_changed(&self.focus);
                cx.notify();
                return;
            }
            Sheet::Group(set) => self.group_folder(&set, text),
            Sheet::Subfolder(parent) => self
                .core
                .folder_with_tabs(self.sidebar.space_id.clone(), parent.clone(), text, vec![])
                .map(|child| {
                    self.closed.remove(&parent);
                    self.tab_list.invalidate();
                    self.tab_list.reveal(&child);
                }),
            Sheet::NewFolder => self
                .core
                .perform(Edit::NewFolder, self.sidebar.space_id.clone(), text)
                .map(|_| ()),
            Sheet::Rename(_) | Sheet::RenameSpace(_) => {
                let Some(ticket) = self.field.rename.clone() else {
                    return;
                };
                if !self.core.is_isolated() {
                    self.save_field(Ok(FieldWrite::Rename(ticket, text)), w, cx);
                    return;
                }
                ticket.save(text)
            }
            Sheet::NewIsolated => {
                self.open_isolated(None, text, cx);
                return;
            }
            Sheet::AddList => {
                let at = w.viewport_size();
                let at = point(at.width * 0.36, at.height * 0.2);
                // A bare host is as good as the full address. Only HTTPS counts.
                let address = if text.contains("://") {
                    text
                } else {
                    format!("https://{text}")
                };
                self.filter(blocking::Action::Review(address), None, at, w, cx);
                return;
            }
            Sheet::NewSpace => self
                .core
                .create_space(text)
                .map(|id| self.switch_space(id, cx)),
            Sheet::Split(_, _) | Sheet::Find | Sheet::History | Sheet::Rules => return,
        };
        match result {
            Ok(()) => {
                self.dismiss();
                self.update_side(cx);
            }
            Err(e) => self.field_error(e),
        }
    }

    fn field_error(&mut self, error: LabError) {
        // Keep the draft and show the name a deliberate retry would replace.
        // Another change before the retry must prompt another review.
        if matches!(error, LabError::NameChanged)
            && let Some(Sheet::Rename(id) | Sheet::RenameSpace(id)) = &self.editing
            && let Ok((ticket, name)) = self
                .core
                .rename_field(matches!(&self.editing, Some(Sheet::RenameSpace(_))), id)
        {
            self.field.rename = Some(ticket);
            self.field.current_name = Some(name);
        }
        self.tell(error.to_string());
    }

    /// The session writer can be busy with an incoming batch. Wait for it
    /// on a worker so the window keeps painting. The editor stays open and
    /// says so until the edit is durable. The sidebar, the window title and
    /// the peers only ever see the committed edit.
    fn save_field(&mut self, write: Result<FieldWrite, LabError>, w: &mut Window, cx: &mut Cx) {
        if self.field.saving {
            return;
        }
        let prepared = match write {
            Ok(prepared) => prepared,
            Err(error) => {
                self.tell(error.to_string());
                cx.notify();
                return;
            }
        };
        self.field.hold(&self.composition);
        w.notify_text_input_changed(&self.focus);
        let owner = Arc::downgrade(&self.core);
        let editor = Arc::downgrade(&self.field.session);
        cx.notify();
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { prepared.save() })
                .await;
            let _ = entity.update(cx, |this, cx| {
                if this.sidebar.locked
                    || !owner.ptr_eq(&Arc::downgrade(&this.core))
                    || !editor.ptr_eq(&Arc::downgrade(&this.field.session))
                {
                    return;
                }
                this.field.saving = false;
                match result {
                    Ok(Some((space, visit))) => this.open_from_editor(space, visit, cx),
                    Ok(None) => {
                        this.dismiss();
                        this.update_side(cx);
                    }
                    Err(error) => this.field_error(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn finder(&mut self, window: &Window, cx: &mut Cx) -> AnyElement {
        let p = self.theme;
        let entries = self.choices();
        if let Some(index) = self.choice.follow(&entries) {
            self.choice_scroll.scroll_to_item(index);
        }
        let selected = self.choice.find(&entries);
        // The field and a result can never both claim accessibility focus.
        // A result that disappeared gives it back to the field.
        let announced = self.announces_choice();
        let browsing = self.choice.browsing() && selected.is_some();
        let kind = self.editing.as_ref().unwrap();
        let outside = move |this: &mut Browser, _: &MouseDownEvent, _: &mut Window, cx: &mut Cx| {
            // A click never discards a name that is still being saved.
            if !this.field.saving {
                this.dismiss();
            }
            cx.stop_propagation();
            cx.notify();
        };
        if matches!(kind, Sheet::Rules) {
            return self.rules_view(window, cx);
        }
        if matches!(kind, Sheet::Find) {
            let (index, total) = self.page().map(|p| p.matches).unwrap_or_default();
            let matches = if cfg!(all(target_os = "macos", feature = "mac-webkit-tabs"))
                && self.page().is_some_and(|p| p.engine == "WebKit")
            {
                // WKFindResult reports success, never the number of matches.
                if total == 0 { "–" } else { "Found" }.to_owned()
            } else {
                format!("{index} / {total}")
            };
            return popup_card(p)
                .id("find-panel")
                .occlude()
                .absolute()
                .right(px(if self.prefs.right_side && self.docked() {
                    self.prefs.sidebar_width as f32 + 14.
                } else {
                    18.
                }))
                .top(px(18.))
                .w(px(336.))
                .rounded(px(11.))
                .flex_row()
                .items_center()
                .p(px(6.))
                .pl(px(12.))
                .gap(px(5.))
                .child(
                    self.text_field("Find in page", 14., cx)
                        .when(announced, |el| el.aria_active_descendant()),
                )
                .child(caption(matches, p.quiet))
                .child(self.tool(
                    "find-back",
                    "chevron-up",
                    "Previous",
                    Op::FindNext(false),
                    cx,
                ))
                .child(self.tool("find-next", "chevron-down", "Next", Op::FindNext(true), cx))
                .child(
                    self.tool("find-close", "x", "Close", Op::Disabled, cx)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.web(Web::Find {
                                text: "".into(),
                                forward: true,
                                next: false,
                            });
                            this.dismiss();
                            cx.notify();
                        })),
                )
                .into_any_element();
        }
        let (glyph, placeholder) = match kind {
            Sheet::Go if self.preview.is_some() => ("eye", "Open in Preview"),
            Sheet::New | Sheet::Go => ("search", "Search or enter an address"),
            Sheet::History => ("history", "Search history"),
            Sheet::LoginInput(passwords::InputKind::Search) => {
                ("search", "Search by title or website")
            }
            Sheet::LoginInput(passwords::InputKind::Username) => {
                ("key-round", "Username for the new login")
            }
            Sheet::PasswordAccount(_) => ("key-round", "1Password account name"),
            Sheet::NewFolder | Sheet::Subfolder(_) | Sheet::Group(_) => {
                ("folder-plus", "Name this folder")
            }
            Sheet::NewSpace => ("layers", "Name this Space"),
            Sheet::NewIsolated => ("box", "Name this isolated Space"),
            Sheet::AddList => ("list-filter", "Address of a filter list"),
            Sheet::RenameSpace(_) => ("pencil", "Rename Space"),
            Sheet::Rename(_) => ("pencil", "Rename tab or folder"),
            Sheet::Split(_, false) => ("columns-2", "Choose a tab for the other side"),
            Sheet::Split(_, true) => ("rows-2", "Choose a tab to show below"),
            Sheet::Find | Sheet::Rules => unreachable!(),
        };
        let finder = matches!(kind, Sheet::New | Sheet::Go);
        let history = matches!(kind, Sheet::History);
        let width = (if finder || history { 644.0_f32 } else { 478. })
            .min(f32::from(window.viewport_size().width) - 40.);
        let top = (f32::from(window.viewport_size().height) * 0.20).clamp(40., 220.);
        let max_height = (f32::from(window.viewport_size().height) - top - 100.).max(96.);
        let mut panel = popup_card(p)
            .id("finder")
            .occlude()
            .w(px(width))
            .mt(px(top))
            .rounded(px(17.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                hbox()
                    .h(px(60.))
                    .px(px(18.))
                    .gap(px(12.))
                    .text_color(p.sub)
                    .child(icon(glyph, 20.).text_color(p.sub))
                    .child(
                        self.text_field(placeholder, 17., cx)
                            .when(announced && !browsing && !self.field.saving, |el| {
                                el.aria_active_descendant()
                            }),
                    )
                    .child(if self.field.saving {
                        const SAVING: &str = "Saving…";
                        caption(SAVING, p.sub)
                            .id("field-saving")
                            .role(Role::Status)
                            .aria_label(SAVING)
                            .when(announced, |el| el.aria_active_descendant())
                            .flex_none()
                            .into_any_element()
                    } else {
                        self.tool(
                            "finder-go",
                            "corner-down-left",
                            "Open",
                            self.choice.op(&entries),
                            cx,
                        )
                        .into_any_element()
                    }),
            );
        if let Some(name) = &self.field.current_name {
            let label = format!("Current name · {name}");
            panel = panel.child(
                caption(label.clone(), p.sub)
                    .id("rename-review")
                    .role(Role::Status)
                    .aria_label(label)
                    .px(px(18.))
                    .pb(px(16.))
                    .truncate(),
            );
        }
        if matches!(kind, Sheet::PasswordAccount(_)) {
            panel = panel.child(
                div()
                    .px(px(18.))
                    .pb(px(16.))
                    .text_size(px(12.))
                    .text_color(p.sub)
                    .child("Enter the account name as it appears in the 1Password sidebar."),
            );
        }
        if matches!(kind, Sheet::NewIsolated) {
            panel = panel.child(
                div()
                    .px(px(18.))
                    .pb(px(16.))
                    .text_size(px(12.))
                    .text_color(p.sub)
                    .child("This Space has its own tabs, history, cookies and site data."),
            );
        }
        if !entries.is_empty() {
            let mut rows = vbox()
                .id("options")
                .track_scroll(&self.choice_scroll)
                .max_h(px(max_height))
                .overflow_y_scroll()
                .border_t_1()
                .border_color(p.line)
                .p(px(7.))
                .gap(px(1.));
            for (i, e) in entries.into_iter().enumerate() {
                let active = selected == Some(i);
                let id = match &e.op {
                    Op::Switch(_, id) => Some(id.as_str()),
                    _ => None,
                };
                let symbol = if let Some(id) = id {
                    self.site_icon(id, 17.)
                } else {
                    icon(e.glyph, 17.).text_color(p.sub).into_any_element()
                };
                // Repeated visits differ only in their time.
                let spoken = if history {
                    [e.label.as_str(), &e.note, &e.shortcut]
                        .into_iter()
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join(", ")
                } else {
                    e.label.clone()
                };
                let label = vbox()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.))
                    .child(
                        ellipsis(e.label.clone())
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .when(!e.note.is_empty(), |el| {
                        el.child(ellipsis(e.note).text_size(px(11.5)).text_color(p.quiet))
                    });
                rows = rows.child(
                    hbox()
                        .id(("choice", i))
                        .role(Role::Button)
                        .aria_label(spoken)
                        .when(announced && browsing && active, |row| {
                            row.aria_active_descendant()
                        })
                        .w_full()
                        .h(px(47.))
                        .flex_none()
                        .px(px(12.))
                        .gap(px(13.))
                        .rounded(px(9.))
                        .cursor_pointer()
                        .when(active, |row| row.bg(p.hover))
                        .hover(|s| s.bg(p.field))
                        .child(symbol)
                        .child(label)
                        .when(!e.shortcut.is_empty(), |row| {
                            row.child(caption(e.shortcut, p.quiet).flex_none())
                        })
                        .on_click(cx.listener(move |this, _, w, cx| this.run(e.op.clone(), w, cx))),
                );
            }
            panel = panel.child(rows);
        } else if history {
            let status = self.visits.status(self.field.line.text().trim());
            panel = panel.child(
                caption(status, p.sub)
                    .id("history-status")
                    .role(Role::Status)
                    .aria_label(status)
                    .px(px(19.))
                    .pb(px(15.))
                    .text_size(px(12.)),
            );
        } else if matches!(kind, Sheet::Split(..)) || finder && self.field.line.text().is_empty() {
            let help = if self.preview.is_some() {
                "This address opens in Preview."
            } else if finder {
                "Type > to find a browser command."
            } else {
                "Choose another tab in this Space that isn’t already split."
            };
            panel = panel.child(
                div()
                    .px(px(19.))
                    .pb(px(15.))
                    .text_size(px(12.))
                    .text_color(p.quiet)
                    .child(help),
            );
        }
        div()
            .id("finder-shade")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_start()
            .bg(rgba(if p.dark { 0x0b0c184d } else { 0x1013243d }))
            .on_mouse_down(MouseButton::Left, cx.listener(outside))
            .child(panel)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{DropTarget, Op, Panel, Session, folder_commands};

    #[test]
    fn folder_commands_cover_one_space_and_tell_reused_names_apart() {
        let home = tempfile::tempdir().unwrap();
        let core = Session::desktop(home.path(), None).unwrap();
        let space = core.workspace(String::new()).space_id;
        let folder = |space: &str, parent: &str, name: &str| {
            core.folder_with_tabs(space.into(), parent.into(), name.into(), vec![])
                .unwrap()
        };
        let work = folder(&space, "", "Work");
        let docs = folder(&space, &work, "Docs");
        let nested = folder(&space, &docs, "Docs");
        let personal = folder(&space, "", "Personal");
        let other = folder(&space, &personal, "Docs");
        let page = core
            .open_url(space.clone(), "https://example.test/".into())
            .unwrap()
            .id;
        core.relocate(page, DropTarget::Inside, nested.clone())
            .unwrap();
        let elsewhere = core.create_space("Another".into()).unwrap();
        folder(&elsewhere, "", "Private");

        let listed: Vec<_> = folder_commands(&core.workspace(space).rows)
            .into_iter()
            .map(|entry| {
                let Op::Menu(Panel::Tab(id)) = entry.op else {
                    panic!("Not a folder menu");
                };
                (entry.label, entry.note, id)
            })
            .collect();
        let expected = [
            ("Folder menu · Work", "", work),
            ("Folder menu · Docs", "In Work", docs),
            ("Folder menu · Docs", "In Work › Docs", nested),
            ("Folder menu · Personal", "", personal),
            ("Folder menu · Docs", "In Personal", other),
        ]
        .map(|(label, note, id)| (label.to_owned(), note.to_owned(), id));
        assert_eq!(listed, expected);
    }
}
