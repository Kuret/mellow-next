use super::*;
use mellow_session::AddressMove;

impl Browser {
    pub(super) fn refresh_moves(&mut self) {
        self.interrupted = self.core.pending_address_moves();
        if !self.interrupted.is_empty() {
            self.tell("An address move was interrupted. Open Unfinished moves to review it.");
        }
    }

    pub(super) fn can_move_address(&self, id: &str, url: &str, revision: &str) -> bool {
        !self.sidebar.locked
            && self.preview.is_none()
            && self.pages.get(id).is_none_or(|page| {
                !page.document.private_result
                    && page.document.url == url
                    && page.document.navigation_id() == Some(revision)
                    && page.panel == BlockerPanel::Closed
                    && page.switching().is_none()
                    && !page.loading
            })
    }

    pub(super) fn review_move(&mut self, tab: String, target: String, at: Pos) {
        match self.core.review_address_move(tab, target) {
            Ok(review)
                if review.receipt.is_some()
                    || self.can_move_address(&review.tab, &review.url, &review.revision) =>
            {
                self.popup(Panel::ConfirmMove(Box::new(review)), at)
            }
            Ok(_) => self.tell("Open this tab’s saved address before moving it."),
            Err(e) => {
                self.interrupted = self.core.pending_address_moves();
                self.tell(e.to_string());
            }
        }
    }

    pub(super) fn move_address(&mut self, request: AddressMove, cx: &mut Cx) {
        if !request.available
            || !self.can_move_address(&request.tab, &request.url, &request.revision)
        {
            self.tell("The page changed. Review the address again.");
            return;
        }
        let core = self.core.clone();
        let owner = Arc::downgrade(&core);
        let label = request.target.label.clone();
        let id = request.tab.clone();
        self.importing = true;
        self.dismiss();
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { core.confirm_address_move(request) })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.importing = false;
                if !owner.ptr_eq(&Arc::downgrade(&this.core)) || this.sidebar.locked {
                    cx.notify();
                    return;
                }
                // Normal reconciliation retains a draft in its original
                // partition. Never hand a renderer to the other session.
                let draft = this.pages.get(&id).is_some_and(Page::needs_recovery);
                this.update_side(cx);
                if !owner.ptr_eq(&Arc::downgrade(&this.core)) || this.sidebar.locked {
                    cx.notify();
                    return;
                }
                this.refresh_moves();
                match result {
                    Ok(_) if draft => {
                        this.tell("Address moved. Your draft is in Recovered on this device.")
                    }
                    Ok(_) => this.tell(format!("Address moved to {label}.")),
                    Err(_) if !this.interrupted.is_empty() => (),
                    Err(e) => this.tell(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
