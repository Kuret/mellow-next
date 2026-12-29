//! Native preedit belongs to one focused off-screen view. In particular a
//! late final string must not become ordinary input in the next document.
use super::*;

#[derive(Default)]
pub(super) struct Ime {
    active: bool,
    waiting: Option<Instant>,
    queue: std::collections::VecDeque<Control>,
}

impl Ime {
    pub(super) fn abandon(&mut self) {
        self.active = false;
        self.ready();
        self.queue.clear();
    }

    pub(super) fn ready(&mut self) {
        self.waiting = None;
    }

    fn begin(&mut self, initial: bool) -> bool {
        if !self.active && !initial {
            return false;
        }
        self.active = true;
        self.waiting = Some(Instant::now());
        true
    }

    fn end(&mut self) -> bool {
        self.ready();
        std::mem::take(&mut self.active)
    }

    // Only keyboard input depends on a pending preedit. A focus change,
    // a navigation, a hidden view or an explicit cancel must cut ahead.
    pub(super) fn defer(&mut self, command: &Control) -> bool {
        if self.waiting.is_some()
            && matches!(command,
                Control::Web(action) | Control::SignIn { action, .. }
                    if action.keyboard_input())
        {
            // Keep the focus generation until the deferred action is released.
            self.queue.push_back(command.clone());
            return true;
        }
        false
    }

    pub(super) fn next(&mut self) -> Result<Option<Control>, ()> {
        if let Some(sent) = self.waiting {
            if self.queue.len() >= 64 || sent.elapsed() >= Duration::from_secs(2) {
                self.abandon();
                return Err(());
            }
            return Ok(None);
        }
        Ok(self.queue.pop_front())
    }
}

impl State {
    fn stop_composition(&self) -> bool {
        self.ime.lock().unwrap().end()
    }

    pub(super) fn cancel_composition(&self, host: &BrowserHost) {
        let mut ime = self.ime.lock().unwrap();
        if ime.active {
            ime.abandon();
            drop(ime);
            host.ime_cancel_composition();
        }
    }

    pub(super) fn composition(&self, host: &BrowserHost, command: &Control, hidden: bool) -> bool {
        use WebAction::*;
        let action = match command {
            Control::Web(action) => action,
            Control::Freeze(true) | Control::Inspector(..) | Control::Dialog(_) => {
                self.cancel_composition(host);
                return false;
            }
            _ => return false,
        };
        // CEF requires a non-null CefRange::InvalidRange() to replace only
        // the current composition or selection.
        let current = Range {
            from: u32::MAX,
            to: u32::MAX,
        };
        match action {
            Compose {
                text,
                start,
                end,
                initial,
            } => {
                if hidden || self.covered() {
                    return true;
                }
                if *initial {
                    self.cancel_composition(host);
                }
                if !self.ime.lock().unwrap().begin(*initial) {
                    return true;
                }
                let line = CompositionUnderline {
                    range: Range {
                        from: 0,
                        to: text.encode_utf16().count() as u32,
                    },
                    style: CompositionUnderlineStyle::SOLID,
                    ..Default::default()
                };
                host.ime_set_composition(
                    Some(&CefString::from(text.as_str())),
                    Some(&[line]),
                    Some(&current),
                    Some(&Range {
                        from: *start,
                        to: *end,
                    }),
                );
            }
            CommitComposition(text) => {
                if self.stop_composition() && !hidden && !self.covered() {
                    host.ime_commit_text(Some(&CefString::from(text.as_str())), Some(&current), 0);
                }
            }
            FinishComposition => {
                if self.stop_composition() && !hidden && !self.covered() {
                    host.ime_finish_composing_text(0);
                }
            }
            CancelComposition => self.cancel_composition(host),
            Focus(false)
            | Click { down: true, .. }
            | Load(_)
            | Back
            | Forward
            | Reload { .. }
            | Blocker(_)
            | Shield(_)
            | Edit(_)
            | Paste(_)
            | Text(_) => {
                self.cancel_composition(host);
                return false;
            }
            _ => return false,
        }
        true
    }

    pub(super) fn composition_bounds(&self, glyphs: Option<&[Rect]>) {
        if !self.ime.lock().unwrap().active || self.covered() {
            return;
        }
        let Some(first) = glyphs.and_then(|rects| rects.first()) else {
            return;
        };
        let (width, height) = self.size.lock().unwrap().pair();
        self.emit(WebEvent::CompositionBounds {
            x: first.x.clamp(0, width - 1) as u32,
            y: first.y.clamp(0, height - 1) as u32,
            height: first.height.clamp(1, height) as u32,
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_confirmed_preedit_releases_the_key_queue() {
        let mut ime = Ime::default();
        let commit = WebAction::CommitComposition("日本".into());
        let next = WebAction::Text("!".into());
        assert!(!ime.begin(false));
        assert!(ime.begin(true));
        for action in [&commit, &next] {
            assert!(ime.defer(&Control::Web(action.clone())));
        }
        assert!(!ime.defer(&Control::Freeze(true)));
        assert!(!ime.defer(&Control::Web(WebAction::CancelComposition)));
        assert!(ime.next().unwrap().is_none());
        ime.ready();
        assert_eq!(ime.next().unwrap(), Some(Control::Web(commit.clone())));
        assert!(ime.end());
        assert_eq!(ime.next().unwrap(), Some(Control::Web(next)));
        assert!(ime.begin(true));
        assert!(ime.defer(&Control::Web(commit)));
        ime.abandon();
        ime.ready();
        assert!(ime.next().unwrap().is_none());
        assert!(!ime.end());
    }

    #[test]
    fn a_deferred_sign_in_keeps_the_original_field() {
        let mut ime = Ime::default();
        assert!(ime.begin(true));
        let input = Control::SignIn {
            field: std::num::NonZeroU32::new(8).unwrap(),
            action: WebAction::CommitComposition("日本".into()),
        };
        assert!(ime.defer(&input));
        assert!(ime.next().unwrap().is_none());
        ime.ready();
        assert_eq!(ime.next().unwrap(), Some(input));
    }

    #[test]
    fn a_stalled_preedit_cannot_replay_a_late_commit() {
        let mut ime = Ime::default();
        assert!(ime.begin(true));
        assert!(ime.defer(&Control::Web(WebAction::CommitComposition("late".into()))));
        ime.waiting = Some(Instant::now() - Duration::from_secs(3));
        assert_eq!(ime.next(), Err(()));
        assert!(!ime.active);
        assert!(ime.queue.is_empty());
    }
}
