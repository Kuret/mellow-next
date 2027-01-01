//! Preflight a replacement without handing it the current document. Until
//! a GET has committed and painted, the old renderer still owns the tab.
//! In particular the candidate cannot write a title, history or a redirect.
use super::*;

pub(super) struct Switch {
    next: Box<Page>,
    id: String,
    revision: String,
    cancelled: bool,
    pending: FirstPaint,
}

#[derive(Default)]
struct FirstPaint {
    events: Vec<WebEvent>,
    version: bool,
    committed: bool,
    paint: Option<mellow_host::Surface>,
    blocking: Blocking,
}

impl FirstPaint {
    fn native_ready(&self, painted: bool) -> bool {
        painted && self.version && self.committed
    }

    fn push(
        &mut self,
        events: Vec<WebEvent>,
        paint: Option<mellow_host::Surface>,
    ) -> Result<bool, ()> {
        for event in events {
            match &event {
                WebEvent::Upload(_)
                | WebEvent::Dialog(_)
                | WebEvent::Download(_)
                | WebEvent::Failure { .. }
                | WebEvent::Stopped { .. }
                | WebEvent::Address { share: false, .. } => return Err(()),
                WebEvent::Version(_) => self.version = true,
                WebEvent::Address {
                    same_document: true,
                    ..
                } if !self.committed => return Err(()),
                WebEvent::Address { share: true, .. } => {
                    self.committed = true;
                }
                WebEvent::Filtering {
                    enabled,
                    blocked,
                    recent,
                } => {
                    self.blocking.report(*enabled, *blocked, recent.clone());
                    continue;
                }
                WebEvent::Refused
                | WebEvent::InputInterrupted
                | WebEvent::Context { .. }
                | WebEvent::Open { .. }
                | WebEvent::CompositionBounds { .. }
                | WebEvent::Selection(_)
                | WebEvent::Edited => continue,
                _ => {}
            }
            if self.events.len() >= 192 {
                return Err(());
            }
            self.events.push(event);
        }
        if paint.is_some() {
            self.paint = paint;
        }
        Ok(self.version && self.committed && self.paint.is_some())
    }
}

/// The engine of a candidate that failed or that the user stopped. Reload
/// and a typed address then keep working in the current engine, and the
/// synced preference stays as it is. A preference that resolves to another
/// engine, or choosing an engine again, clears it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Declined(Option<&'static str>);

impl Declined {
    /// The engine a deliberate load should move the page to first.
    fn pending(self, target: &'static str, current: &'static str) -> Option<&'static str> {
        (target != current && self.0 != Some(target)).then_some(target)
    }

    fn follow(&mut self, target: &'static str) {
        if self.0 != Some(target) {
            self.0 = None;
        }
    }
}

impl Switch {
    pub(super) fn resize(&mut self, visible: bool, bounds: Bounds<Pixels>, scale: Option<f32>) {
        if !visible {
            self.cancelled = true;
            return;
        }
        self.next.display(true, false, bounds, scale);
        if self
            .pending
            .paint
            .as_ref()
            .is_some_and(|p| !self.next.size.accepts(p.size()))
        {
            self.pending.paint = None;
        }
    }
    fn ready(&mut self) -> Result<bool, ()> {
        self.next.advance_native();
        let Some(host) = &self.next.host else {
            return Err(());
        };
        if host.error().is_some() || self.next.started.elapsed() > Duration::from_secs(30) {
            return Err(());
        }
        let paint = host.take_surface();
        let painted = self.pending.push(host.events(), paint)?;
        Ok(painted || self.pending.native_ready(self.next.native_painted()))
    }
}

impl Page {
    pub fn mute(&mut self, muted: bool) {
        self.muted = muted;
        if let Some(host) = &self.host {
            host.web(WebAction::Mute(muted));
        }
    }

    pub fn switching(&self) -> Option<&'static str> {
        self.replacement
            .as_ref()
            .filter(|s| !s.cancelled)
            .map(|s| s.next.engine)
    }
    /// The engine a deliberate load should leave this page in. Only a page
    /// that has to start again takes the platform fallback.
    pub fn engine_for(&self, requested: &str) -> &'static str {
        // The lab pins a few controlled pages to Ladybird locally. Reload
        // must agree with the route taken by spawn for those fixtures.
        #[cfg(all(target_os = "linux", feature = "ladybird-lab"))]
        if self.engine == "Ladybird" && ladybird_fixture(&self.document.url) {
            return self.engine;
        }
        let installed = Adapters::installed().for_tabs(self.restricted);
        if self.crashed() {
            installed.resolve(requested)
        } else {
            installed.resolve_live(requested, self.engine)
        }
    }
    /// The engine Reload or a typed address should move this page to first.
    pub fn pending_engine(&self, requested: &str) -> Option<&'static str> {
        self.declined
            .pending(self.engine_for(requested), self.engine)
    }
    pub fn cancel_switch(&mut self, cx: &mut App) {
        if let Some(mut pending) = self.replacement.take() {
            pending.next.retire(cx);
        }
    }
    /// The user stopped the candidate. A later load won't start it again.
    pub fn decline_switch(&mut self, cx: &mut App) {
        if let Some(engine) = self.switching() {
            self.declined = Declined(Some(engine));
        }
        self.cancel_switch(cx);
    }
    /// Inspect the row only for pages with a pending or declined switch.
    /// A row missing from this Space can still own a live page in another.
    pub fn follow_preference<'a>(
        &mut self,
        requested: impl FnOnce() -> Option<&'a str>,
        cx: &mut App,
    ) {
        if self.replacement.is_none() && self.declined.0.is_none() {
            return;
        }
        let Some(name) = requested() else {
            self.cancel_switch(cx);
            return;
        };
        let target = self.engine_for(name);
        if self.switching().is_some_and(|engine| engine != target) {
            self.cancel_switch(cx);
        }
        self.declined.follow(target);
    }
    pub(super) fn keep_current(&mut self) {
        if let Some(pending) = self.replacement.as_mut() {
            pending.cancelled = true;
        }
    }
    pub fn begin_switch(
        &mut self,
        row: &Row,
        scale: f32,
        core: &Session,
        space: &str,
        storage: &mut Storage,
        cx: &mut App,
    ) {
        self.cancel_switch(cx);
        if self.document.detached()
            || self.capture.is_some()
            || self.download.is_some()
            || !self.visible
            || self.engine == self.engine_for(&row.requested)
        {
            return;
        }
        // Only an engine choice or a load for another target gets here.
        self.declined = Declined::default();
        let mut next = Page::open(row, self.bounds, scale, core, storage);
        // A candidate can paint off-screen but should never play over
        // the page that still owns this pane.
        next.mute(true);
        next.document.viewed_in(core, space);
        self.replacement = Some(Switch {
            next: Box::new(next),
            id: row.id.clone(),
            revision: row.navigation_id.clone(),
            cancelled: false,
            pending: FirstPaint::default(),
        });
    }
    pub fn wake_on_output(&self, wake: &std::task::Waker) -> bool {
        let subscribed = self
            .host
            .as_ref()
            .is_none_or(|host| host.wake_on_output(wake));
        if let Some(pending) = &self.replacement {
            return pending.next.wake_on_output(wake) && subscribed;
        }
        subscribed
    }

    /// `hold` is true while the session writer is busy on a worker. Frames,
    /// prompts and input continue. What must be recorded waits in order.
    pub fn poll(
        &mut self,
        core: &Session,
        hold: bool,
        out: &mut Vec<Signal>,
        cx: &mut App,
    ) -> bool {
        let changed = self.poll_current(core, hold, out, cx);
        let Some(mut pending) = self.replacement.take() else {
            return changed;
        };
        if pending.cancelled || !self.visible || self.document.detached() {
            pending.next.retire(cx);
            return true;
        }
        match pending.ready() {
            // Drain the new host even while saving. Only adoption needs the writer.
            Ok(false) => {
                self.replacement = Some(pending);
                return changed;
            }
            Ok(true) if hold => {
                self.replacement = Some(pending);
                return changed;
            }
            Err(()) => {
                self.declined = Declined(Some(pending.next.engine));
                out.push(Signal::SwitchFailed(pending.next.engine));
                pending.next.retire(cx);
            }
            Ok(true) => {
                if !core
                    .engine_for_visit(pending.id, pending.revision)
                    .is_some_and(|requested| self.engine_for(&requested) == pending.next.engine)
                {
                    out.push(Signal::SwitchInterrupted);
                    pending.next.retire(cx);
                    return true;
                }
                if !self.muted {
                    pending.next.mute(false);
                }
                let mut previous = std::mem::replace(self, *pending.next);
                if previous.needs_recovery() && !previous.crashed() {
                    previous.document.detach();
                    previous.hide();
                    out.push(Signal::Preserve(Box::new(previous)));
                } else {
                    previous.retire(cx);
                }
                self.apply(core, pending.pending.events, pending.pending.paint, out, cx);
                self.blocking.merge(pending.pending.blocking);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn address(share: bool) -> WebEvent {
        WebEvent::Address {
            share,
            same_document: false,
            url: "https://site.test/".into(),
        }
    }
    fn paint() -> Option<mellow_host::Surface> {
        let size = Size::new(240, 150);
        Some(mellow_host::Surface::Pixels(mellow_host::Frame {
            size,
            pixels: vec![0; 240 * 150 * 4],
        }))
    }
    #[test]
    fn a_declined_engine_is_left_alone_by_reload_and_typed_addresses() {
        let mut declined = Declined::default();
        // A preference that arrived for a live page applies on the next load.
        assert_eq!(declined.pending("Chromium", "Gecko"), Some("Chromium"));
        assert_eq!(declined.pending("Gecko", "Gecko"), None);
        declined = Declined(Some("Chromium"));
        assert_eq!(declined.pending("Chromium", "Gecko"), None);
        // Unrelated sidebar changes keep it. Another target is not held back.
        declined.follow("Chromium");
        assert_eq!(declined.pending("Chromium", "Gecko"), None);
        assert_eq!(declined.pending("WebKit", "Gecko"), Some("WebKit"));
        // Once a different preference took effect, coming back may try again.
        declined.follow("Gecko");
        assert_eq!(declined, Declined::default());
        assert_eq!(declined.pending("Chromium", "Gecko"), Some("Chromium"));
    }
    #[test]
    fn an_engine_for_other_devices_replaces_a_declined_one_without_a_switch() {
        let windows = Adapters(3);
        let mut declined = Declined(Some("Chromium"));
        let kept = windows.resolve_live("WebKit", "Gecko");
        declined.follow(kept);
        assert_eq!(declined.pending(kept, "Gecko"), None);
        // WebKit was a different preference, so Chromium may be tried again.
        let again = windows.resolve_live("Chromium", "Gecko");
        declined.follow(again);
        assert_eq!(declined.pending(again, "Gecko"), Some("Chromium"));
    }
    #[test]
    fn native_replacement_requires_a_fresh_render_without_a_bitmap_surface() {
        let mut state = FirstPaint::default();
        assert!(!state.native_ready(true));
        state
            .push(vec![WebEvent::Version("26.4".into())], None)
            .unwrap();
        assert!(!state.native_ready(true));
        state.push(vec![address(true)], None).unwrap();
        assert!(!state.native_ready(false));
        assert!(state.native_ready(true));
        assert!(state.paint.is_none());
        assert!(!state.native_ready(false));
    }
    #[test]
    fn swapping_needs_a_runtime_version_a_committed_get_and_a_frame() {
        let mut state = FirstPaint::default();
        assert_eq!(state.push(vec![address(true)], None), Ok(false));
        assert_eq!(state.push(vec![], paint()), Ok(false));
        assert_eq!(
            state.push(vec![WebEvent::Version("162.0".into())], None),
            Ok(true)
        );
        let mut other = FirstPaint::default();
        assert_eq!(
            other.push(vec![WebEvent::Version("162.0".into())], paint()),
            Ok(false)
        );
        assert_eq!(other.push(vec![address(true)], None), Ok(true));
    }
    #[test]
    fn history_alone_cannot_confirm_the_replacement_engine() {
        let history = WebEvent::Address {
            url: "https://site.test/editor".into(),
            share: true,
            same_document: true,
        };
        let version = WebEvent::Version("162.0".into());
        let mut state = FirstPaint::default();
        assert!(
            state
                .push(vec![version.clone(), history.clone()], paint())
                .is_err()
        );
        let mut other = FirstPaint::default();
        assert_eq!(
            other.push(vec![version, address(true), history], paint()),
            Ok(true)
        );
    }
    #[test]
    fn failed_loads_and_form_results_never_replace_a_page() {
        for event in [
            address(false),
            WebEvent::Download(mellow_host::DownloadEvent::Offer(
                mellow_host::DownloadOffer {
                    id: mellow_host::DownloadId::MIN,
                    name: "hike.pdf".into(),
                    url: "https://site.test/hike.pdf".into(),
                    bytes: Some(128),
                },
            )),
            WebEvent::Failure {
                url: "https://site.test/".into(),
                code: -2,
            },
        ] {
            assert!(
                FirstPaint::default()
                    .push(
                        vec![WebEvent::Version("162.0".into()), address(true), event],
                        paint()
                    )
                    .is_err()
            );
        }
    }
    #[test]
    fn candidate_input_never_opens_tabs_or_copies_text() {
        let mut state = FirstPaint::default();
        state
            .push(
                vec![
                    WebEvent::Open {
                        url: "https://site.test/".into(),
                        background: false,
                    },
                    WebEvent::Selection("abc".into()),
                    WebEvent::Refused,
                ],
                None,
            )
            .unwrap();
        assert!(state.events.is_empty());
        for blocked in 1..=1000 {
            let report = WebEvent::Filtering {
                enabled: true,
                blocked,
                recent: vec![],
            };
            state.push(vec![report], None).unwrap();
        }
        assert!(state.events.is_empty());
        assert_eq!(state.blocking.blocked, 1000);
        // A replacement that the malware lists refuse never takes the tab over.
        let stopped = WebEvent::Stopped {
            url: "https://bad.test/".into(),
        };
        assert!(FirstPaint::default().push(vec![stopped], None).is_err());
        assert!(
            state
                .push(vec![WebEvent::Cursor(Pointer::Hand); 193], None)
                .is_err()
        );
    }
}
