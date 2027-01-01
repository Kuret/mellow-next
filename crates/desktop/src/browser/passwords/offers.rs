//! An opt-in submission watch can produce a question, never a helper
//! request. Keep the opaque ticket on its original route until consent.
use super::*;

pub(super) struct Observation {
    tab: String,
    generation: u64,
    anchor: LoginTarget,
    document: std::sync::Weak<()>,
    forms: bool,
    submits: bool,
    supports_submits: bool,
    pending: Option<Offer>,
}

pub(super) struct Offer {
    pub ticket: u64,
    pub source: forms::Target,
    pub until: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::browser) enum Answer {
    Save,
    Skip,
    Never,
}

impl Browser {
    pub(super) fn stop_offers(&mut self) {
        self.stop_field_button();
        if let Some(obs) = self.passwords.observation.take()
            && let Some(page) = self.pages.get(&obs.tab)
        {
            page.stop_forms(obs.generation);
        }
    }

    fn offer_page(&self) -> Option<&Page> {
        let settings = self.passwords.scope.as_ref()?.settings.as_ref()?;
        // Without the helper nothing can be saved, so no page is watched.
        if !Worker::installed()
            || !self.activated
            || !settings.suggest_saves
            || !self.page_input_allowed()
            || self.typing.is_some()
            || !settings
                .accounts
                .iter()
                .any(|a| a.confirmed && settings.allowed.contains(&a.id))
        {
            return None;
        }
        let page = self.native_page()?;
        if page.engine == "Ladybird" {
            return None;
        }
        page.text_focus()?;
        Some(page)
    }

    fn offer_target(&self) -> Option<LoginTarget> {
        let settings = self.passwords.scope.as_ref()?.settings.as_ref()?;
        let target = self.offer_page()?.password_target()?;
        let key = mellow_session::password_site(&target.origin)?;
        (!settings.exclusions.contains(&key)).then_some(target)
    }

    pub(super) fn poll_offers(&mut self) -> bool {
        // A single history update can span two UI ticks. Wait for the
        // origin check before reading events or offering any action.
        if let Some(page) = self.offer_page()
            && page.loading
            && self.passwords.observation.as_ref().is_some_and(|obs| {
                obs.tab == self.active
                    && obs.document.ptr_eq(&page.submission_document())
                    && obs
                        .pending
                        .as_ref()
                        .is_none_or(|offer| Instant::now() < offer.until)
            })
        {
            return false;
        }
        let offer = self.offer_target();
        let button = self
            .field_button_target()
            .filter(|_| self.page().is_some_and(|p| p.engine != "Ladybird"));
        let forms = button.is_some();
        let submits = offer.is_some();
        let Some(anchor) = offer.or(button) else {
            let changed = self.passwords.observation.is_some();
            self.stop_offers();
            return changed;
        };
        let page = self.page().unwrap();
        let document = page.submission_document();
        if self.passwords.observation.as_ref().is_none_or(|obs| {
            obs.tab != self.active
                || obs.forms != forms
                || obs.submits != submits
                || !obs.document.ptr_eq(&document)
                || obs.anchor.origin != anchor.origin
                || obs
                    .pending
                    .as_ref()
                    .is_some_and(|offer| Instant::now() >= offer.until)
        }) {
            self.stop_offers();
            let generation = self.passwords.next();
            self.page().unwrap().send_form(
                &anchor,
                Command::Watch {
                    generation,
                    forms,
                    submits,
                },
            );
            self.passwords.observation = Some(Observation {
                tab: self.active.clone(),
                generation,
                anchor,
                document,
                forms,
                submits,
                supports_submits: false,
                pending: None,
            });
            return true;
        }
        let events = page.form_events();
        let obs = self.passwords.observation.as_mut().unwrap();
        obs.anchor = anchor;
        let generation = obs.generation;
        let mut changed = false;
        for event in events {
            if forms {
                if let Event::Field(found) = event {
                    changed |= self.field_button_box(generation, found);
                    continue;
                }
                changed |= self.field_button_event(generation, &event);
            }
            let obs = self.passwords.observation.as_mut().unwrap();
            match event {
                Event::Capabilities(caps) => {
                    obs.supports_submits = submits && caps.submits;
                    if !caps.submits {
                        changed |= obs.pending.take().is_some();
                    }
                }
                Event::Submitted { ticket, source } => {
                    changed = true;
                    obs.pending = (obs.supports_submits
                        && ticket != 0
                        && source.document.generation == obs.generation
                        && source.document.origin == obs.anchor.origin
                        && source.save_source())
                    .then(|| Offer {
                        ticket,
                        source,
                        until: Instant::now() + Duration::from_secs(120),
                    });
                }
                _ => {}
            }
        }
        changed
    }

    pub(in crate::browser) fn answer_offer(
        &mut self,
        generation: u64,
        ticket: u64,
        answer: Answer,
        w: &Window,
        cx: &mut Cx,
    ) {
        let Some(obs) = self.passwords.observation.as_ref() else {
            return;
        };
        if obs.generation != generation
            || obs
                .pending
                .as_ref()
                .is_none_or(|offer| offer.ticket != ticket || Instant::now() >= offer.until)
            || obs.tab != self.active
            || self.offer_target().is_none()
            || !self.still_allowed(None)
            || self
                .page()
                .is_none_or(|p| !p.accepts_passwords(&obs.anchor))
            || !w.is_window_active()
        {
            self.stop_offers();
            return;
        }
        let origin = obs.anchor.origin.clone();
        if answer == Answer::Save {
            let obs = self.passwords.observation.take().unwrap();
            self.open_logins(obs.anchor, w.mouse_position(), cx);
            if let Some(view) = self.passwords.panel.as_mut() {
                view.generation = generation;
                view.watching = true;
                view.mode = Mode::Capture;
                view.offer = obs.pending;
                self.reset_login_choice();
            } else if let Some(page) = self.page() {
                page.stop_forms(generation);
            }
        } else {
            self.stop_offers();
            if answer == Answer::Never
                && self
                    .core
                    .set_password_save_excluded(&self.sidebar.space_id, &origin, true)
                    .is_err()
            {
                self.tell("Couldn’t stop offering to save logins for this site.");
            }
        }
    }

    pub(in crate::browser) fn save_question(&self, cx: &mut Cx) -> Option<AnyElement> {
        let obs = self.passwords.observation.as_ref()?;
        let offer = obs.pending.as_ref()?;
        if !self.scope_current()
            || self.offer_target().is_none()
            || Instant::now() >= offer.until
            || self
                .page()
                .is_none_or(|p| !p.accepts_passwords(&obs.anchor))
        {
            return None;
        }
        let mut card = vbox()
            .flex_none()
            .w_full()
            .p(px(8.))
            .gap(px(4.))
            .rounded(px(9.))
            .bg(self.theme.panel)
            .text_size(px(12.))
            .child(format!(
                "Save this login for {} in 1Password?",
                label(&obs.anchor.origin)
            ));
        for (text, answer) in [
            ("Save…", Answer::Save),
            ("Not now", Answer::Skip),
            ("Never for this site", Answer::Never),
        ] {
            let op = Op::SaveOffer(obs.generation, offer.ticket, answer);
            card = card.child(
                div()
                    .id(text)
                    .role(Role::Button)
                    .aria_label(text)
                    .cursor_pointer()
                    .rounded(px(6.))
                    .p(px(5.))
                    .hover(|s| s.bg(self.theme.hover))
                    .child(text)
                    .on_click(cx.listener(move |this, _, w, cx| this.run(op.clone(), w, cx))),
            );
        }
        Some(card.into_any_element())
    }
}
