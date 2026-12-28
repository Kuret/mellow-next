//! Native preedit belongs to one focused off-screen view. In particular a
//! late final string must not become ordinary input in the next document.
use super::*;

impl State {
    fn stop_composition(&self) -> bool {
        self.composing.swap(false, Ordering::AcqRel)
    }

    fn cancel_composition(&self, host: &BrowserHost) {
        if self.stop_composition() {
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
                    self.composing.store(true, Ordering::Release);
                } else if !self.composing.load(Ordering::Acquire) {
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
        if !self.composing.load(Ordering::Acquire) || self.covered() {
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
