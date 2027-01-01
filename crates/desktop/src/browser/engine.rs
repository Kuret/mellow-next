use super::*;

/// A preference may arrive remotely. Only a deliberate user action in this
/// window may instantiate a new engine. History traversal stays with its owner.
#[derive(Clone, Debug)]
pub(super) enum EngineChange {
    Set(String),
    Reload,
    Go(String),
}

#[derive(Clone, Debug)]
pub(super) struct SwitchRequest {
    id: String,
    revision: String,
    pub(super) engine: &'static str,
    pub(super) change: EngineChange,
}

impl Browser {
    pub(super) fn tab_engines(&self) -> Adapters {
        Adapters::installed().for_tabs(self.core.is_protected() || self.preview.is_some())
    }

    /// The engine a deliberate load should leave this tab in. An unloaded
    /// tab opens a new page, so it alone takes the platform fallback.
    fn engine_for(&self, id: &str, requested: &str) -> &'static str {
        match self.pages.get(id) {
            Some(page) => page.engine_for(requested),
            None => self.tab_engines().resolve(requested),
        }
    }

    fn target_engine(&self, row: &Row, change: &EngineChange) -> &'static str {
        let desired = match change {
            EngineChange::Set(value) if value != "Inherit" => value,
            EngineChange::Set(_)
                if !self.sidebar.essentials.iter().any(|r| r.id == row.id)
                    && self.sidebar.space_engine != "Inherit" =>
            {
                &self.sidebar.space_engine
            }
            EngineChange::Set(_) => &self.sidebar.global_engine,
            EngineChange::Reload | EngineChange::Go(_) => &row.requested,
        };
        self.engine_for(&row.id, desired)
    }

    pub(super) fn load_in_tab(&mut self, id: String, action: Web, at: Pos, cx: &mut Cx) {
        let Some(page) = self.pages.get(&id) else {
            return;
        };
        if page.attachment.is_some() && matches!(action, Web::Reload { .. }) {
            if page.download.is_none() {
                self.retire(&id, cx);
                self.select(id, cx);
            } else {
                self.popup(self.download_panel(), at);
            }
            return;
        }
        if let Some(stall) = page.stalled() {
            if let Web::Load(url) = action {
                self.open(url, false, cx);
            } else if self.preview.is_none() && !page.document.detached() {
                self.popup(Panel::ConfirmRestart(id, stall), at);
            } else {
                self.tell("This page isn’t responding. Mellow Next will keep waiting.");
            }
            return;
        }
        if !page.document.detached()
            && !page.crashed()
            && let Some(row) = self.row(&id)
            && page.pending_engine(&row.requested).is_some()
        {
            let change = match action {
                Web::Load(url) => EngineChange::Go(url),
                Web::Reload { .. } => EngineChange::Reload,
                _ => return,
            };
            self.change_engine(id, change, at, cx);
        } else if let Some(page) = self.pages.get_mut(&id) {
            page.action(action);
        }
    }

    pub(super) fn change_engine(&mut self, id: String, change: EngineChange, at: Pos, cx: &mut Cx) {
        let Some(row) = self.row(&id) else { return };
        if let Some(page) = self.pages.get(&id)
            && page.engine != self.target_engine(row, &change)
            && let Some(file) = &page.download
        {
            if file.offered() {
                self.popup(Panel::File(file.ticket), at);
            } else {
                self.tell("Finish or cancel the download before switching engines.");
            }
            return;
        }
        let request = SwitchRequest {
            revision: row.navigation_id.clone(),
            engine: self.target_engine(row, &change),
            change,
            id,
        };
        if self.pages.get(&request.id).is_some_and(|p| {
            p.visible && p.engine != request.engine && p.needs_recovery() && !p.crashed()
        }) {
            self.popup(Panel::ConfirmEngine(request), at);
        } else {
            self.apply_engine(request, cx);
        }
    }

    pub(super) fn apply_engine(&mut self, request: SwitchRequest, cx: &mut Cx) {
        let SwitchRequest {
            id,
            revision,
            engine,
            change,
        } = request;
        if self.revision != self.core.revision() {
            self.update_side(cx);
        }
        let Some(row) = self.row(&id) else { return };
        if row.navigation_id != revision || self.target_engine(row, &change) != engine {
            self.tell("This tab changed elsewhere. Choose the engine again.");
            return;
        }
        if let Some(page) = self.pages.get(&id)
            && page.engine != engine
            && page.capture().is_some()
        {
            self.tell("End camera or microphone access before switching engines.");
            return;
        }
        if let EngineChange::Set(value) = &change
            && row.tab_engine != *value
        {
            if let Err(e) = self
                .core
                .perform(Edit::TabEngine, id.clone(), value.clone())
            {
                self.tell(e.to_string());
                return;
            }
            self.update_side(cx);
        }
        let Some(mut row) = self.row(&id).cloned() else {
            return;
        };
        if row.navigation_id != revision || self.engine_for(&id, &row.requested) != engine {
            return;
        }
        // Keep the previous navigation revision until the candidate reports
        // its own committed GET. A failed launch cannot publish the new URL.
        if let EngineChange::Go(url) = change {
            let Some(dest) = mellow_address::page(&url) else {
                return;
            };
            row.url = dest.url;
            row.host = dest.host;
            row.title.clone_from(&row.host);
        }
        self.send_rules();
        let space = self.space_key();
        if let Some(page) = self.pages.get_mut(&id) {
            if !page.visible {
                if page.engine != engine && !page.needs_recovery() {
                    self.retire(&id, cx);
                }
            } else if page.crashed() {
                let profile = Profile::new(&mut self.storage, space);
                let new = Page::open(&row, page.bounds, self.scale, &self.core, profile);
                page.retire(cx);
                *page = new;
                page.document.viewed_in(&self.core, &self.sidebar.space_id);
            } else {
                page.begin_switch(
                    &row,
                    self.scale,
                    &self.core,
                    &self.sidebar.space_id,
                    Profile::new(&mut self.storage, space),
                    cx,
                );
            }
        }
        if row.requested != "Inherit" && row.requested != engine {
            self.tell(format!(
                "{} is unavailable here. This tab will use {engine}.",
                row.requested
            ));
        }
    }
}
