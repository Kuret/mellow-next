use super::*;

impl Browser {
    pub(super) fn set_tab_engine(
        &mut self,
        id: String,
        value: String,
        confirmed: bool,
        at: Pos,
        cx: &mut Cx,
    ) {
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
}
