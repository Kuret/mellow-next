//! Page events that arrive while the editor has the session writer.
//! Keep draining the renderer. Its queue is bounded and overflow closes the view.

use mellow_host::{DownloadEvent, Surface, WebEvent};
use std::mem::discriminant;

#[derive(Default)]
pub(super) struct Held {
    pub events: Vec<WebEvent>,
    pub frame: Option<Surface>,
    pub between: bool,
    pub blocked: u32,
    loading: bool,
}

impl Held {
    // Events before the first write can run immediately. Later document events
    // must keep their order, including edits and the transition to a private result.
    pub fn collect(&mut self, events: &mut Vec<WebEvent>, loading: bool) -> Result<(), ()> {
        use WebEvent::*;
        events.retain(|e| !matches!(e, Open { .. } | Context { .. }));
        let mut start = 0;
        if self.events.is_empty() {
            self.loading = loading;
            for event in events.iter() {
                match event {
                    Address { .. }
                    | Title { .. }
                    | Icon { .. }
                    | Loading { running: false, .. } => break,
                    Loading { .. } => self.loading = true,
                    Failure { .. } => self.loading = false,
                    _ => {}
                }
                start += 1;
            }
        }
        for event in events.drain(start..) {
            match &event {
                Blocked => {
                    self.blocked = self.blocked.saturating_add(1);
                    continue;
                }
                Loading { running, .. } => {
                    if *running && !self.loading {
                        self.blocked = 0;
                    }
                    self.loading = *running;
                    self.between |= *running;
                }
                Failure { .. } => {
                    self.between = true;
                    self.loading = false;
                }
                Address {
                    same_document: false,
                    ..
                } => {
                    self.between = true;
                    self.events
                        .retain(|e| !matches!(e, Accessibility(_) | SignInField(_)));
                }
                // These describe the current view. An animation, selection or
                // accessibility update must not accumulate one copy per frame.
                Accessibility(_)
                | SignInField(_)
                | Hover(_)
                | Cursor(_)
                | Matches { .. }
                | Selection(_)
                | CompositionBounds { .. } => {
                    self.events
                        .retain(|e| discriminant(e) != discriminant(&event));
                }
                Download(DownloadEvent::Progress { id, .. }) => {
                    self.events.retain(|e| !matches!(e, Download(DownloadEvent::Progress { id: prev, .. }) if id == prev));
                }
                // A changing title or favicon can replace an earlier one on
                // this document, but never across a history or load boundary.
                Title { url, .. } | Icon { url, .. } => {
                    if let Some(i) = self.events.iter().rposition(|e| {
                        matches!(e, Address { .. } | Loading { .. } | Failure { .. })
                            || discriminant(e) == discriminant(&event)
                    }) && matches!(&self.events[i], Title { url: old, .. } | Icon { url: old, .. } if old == url)
                    {
                        self.events.remove(i);
                    }
                }
                _ => {}
            }
            if self.events.len() >= 512 {
                return Err(());
            }
            self.events.push(event);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use WebEvent::*;

    fn title(label: &str) -> WebEvent {
        Title {
            url: "https://tide.example/".into(),
            title: label.into(),
        }
    }

    #[test]
    fn updates_keep_draining_during_a_slow_save() {
        let mut held = Held::default();
        let mut first = vec![Blocked, title("High"), Edited];
        held.collect(&mut first, false).unwrap();
        assert_eq!(first, [Blocked]);
        for i in 0..1024 {
            let mut batch = vec![Blocked, Hover(i.to_string()), title(&i.to_string())];
            held.collect(&mut batch, false).unwrap();
            assert!(batch.is_empty());
        }
        assert_eq!(held.blocked, 1024);
        assert_eq!(held.events, [Edited, Hover("1023".into()), title("1023")]);
        assert!(!held.between);
    }

    #[test]
    fn only_a_new_document_holds_paint_and_old_menus_never_reopen() {
        let mut held = Held::default();
        let address = |same_document| Address {
            url: "https://tide.example/".into(),
            share: false,
            same_document,
        };
        let mut batch = vec![title("One"), Blocked, address(true), title("Two")];
        held.collect(&mut batch, false).unwrap();
        assert!(!held.between);
        let start = Loading {
            running: true,
            back: true,
            forward: false,
        };
        let mut next = vec![
            start.clone(),
            address(false),
            title("Three"),
            Blocked,
            Open {
                url: "https://elsewhere.test/".into(),
                background: false,
            },
        ];
        held.collect(&mut next, false).unwrap();
        assert!(held.between);
        assert_eq!(held.blocked, 1);
        assert_eq!(
            held.events,
            [
                title("One"),
                address(true),
                title("Two"),
                start,
                address(false),
                title("Three")
            ]
        );
    }
}
