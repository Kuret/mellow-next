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
    blocked: u32,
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
                | WebEvent::Address { share: false, .. } => return Err(()),
                WebEvent::Version(_) => self.version = true,
                WebEvent::Address {
                    same_document: true,
                    ..
                } if !self.committed => return Err(()),
                WebEvent::Address { share: true, .. } => {
                    self.committed = true;
                }
                WebEvent::Blocked => {
                    self.blocked = self.blocked.saturating_add(1);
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
        let installed = Adapters::installed();
        if self.crashed() {
            installed.resolve(requested)
        } else {
            installed.resolve_live(requested, self.engine)
        }
    }
    pub fn cancel_switch(&mut self, cx: &mut App) {
        if let Some(mut pending) = self.replacement.take() {
            pending.next.retire(cx);
        }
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

    pub fn poll(&mut self, core: &Session, out: &mut Vec<Signal>, cx: &mut App) -> bool {
        let changed = self.poll_current(core, out, cx);
        let Some(mut pending) = self.replacement.take() else {
            return changed;
        };
        if pending.cancelled || !self.visible || self.document.detached() {
            pending.next.retire(cx);
            return true;
        }
        match pending.ready() {
            Ok(false) => {
                self.replacement = Some(pending);
                return changed;
            }
            Err(()) => {
                out.push(Signal::SwitchFailed(pending.next.engine));
                pending.next.retire(cx);
            }
            Ok(true) => {
                if !core
                    .current_visit(pending.id)
                    .is_some_and(|v| v.navigation_id == pending.revision)
                {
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
                self.blocked = self.blocked.saturating_add(pending.pending.blocked);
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
        state.push(vec![WebEvent::Blocked; 1000], None).unwrap();
        assert_eq!(state.blocked, 1000);
        assert!(
            state
                .push(vec![WebEvent::Cursor(Pointer::Hand); 193], None)
                .is_err()
        );
    }
}
