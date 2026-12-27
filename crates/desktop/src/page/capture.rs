//! Track the shell's consent independently of renderer events. In particular,
//! never treat a late or mismatched request as permission to start an input.
use super::Page;
use mellow_host::{
    CaptureCommand as Command, CaptureEvent as Event, CaptureId, CaptureRequest, Devices,
    capture_origin,
};
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Capture {
    pub id: CaptureId,
    pub origin: String,
    pub stage: CaptureStage,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureStage {
    Starting,
    Listening,
    Asked(Devices),
    Granted(Devices),
    Live(Devices),
}
use CaptureStage::*;

impl Capture {
    pub fn active(&self) -> bool {
        matches!(self.stage, Granted(_) | Live(_))
    }
    fn matches(&self, r: &CaptureRequest) -> bool {
        r.id == self.id && r.origin == self.origin
    }
    fn update(&mut self, event: Event) -> bool {
        match event {
            Event::Listening(id) if self.id == id && self.stage == Starting => {
                self.stage = Listening
            }
            Event::Asked(r) if self.matches(&r) && self.stage == Listening => {
                self.stage = Asked(r.devices)
            }
            Event::InUse { id, devices } if self.id == id && self.active() => {
                self.stage = Live(devices)
            }
            Event::Ended(id) if self.id == id => return false,
            // The grant is recorded before the command leaves this process.
            // A helper notification alone cannot create a grant.
            _ => {}
        }
        true
    }
    fn request(&self) -> Option<CaptureRequest> {
        let Asked(devices) = self.stage else {
            return None;
        };
        Some(CaptureRequest {
            id: self.id,
            origin: self.origin.clone(),
            devices,
        })
    }
}

impl Page {
    pub fn capture(&self) -> Option<&Capture> {
        self.capture.as_ref()
    }

    pub fn capture_origin(&self) -> Option<String> {
        if !self.accepts_page_request()
            || self.loading
            || self.stalled().is_some()
            || self.replacement.is_some()
            || self.inspector.active()
            || self.attachment.is_some()
            || self.download.is_some()
            || self.upload.is_some()
            || self.question.is_some()
            || !self.host.as_ref()?.can_request_capture()
        {
            return None;
        }
        capture_origin(&self.document.url)
    }

    pub fn listen_for_capture(&mut self, origin: String) -> bool {
        if self.capture.is_some() || self.capture_origin().as_ref() != Some(&origin) {
            return false;
        }
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let Ok(next) = NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
        else {
            return false;
        };
        let Some(id) = CaptureId::new(next) else {
            return false;
        };
        if !self.host.as_ref().is_some_and(|host| {
            host.capture(Command::Listen {
                id,
                origin: origin.clone(),
            })
        }) {
            return false;
        }
        self.capture = Some(Capture {
            id,
            origin,
            stage: Starting,
        });
        true
    }

    pub fn allow_capture(&mut self, expected: &Capture) -> bool {
        if self.capture.as_ref() != Some(expected)
            || self.capture_origin().as_ref() != Some(&expected.origin)
        {
            return false;
        }
        let Some(request) = expected.request() else {
            return false;
        };
        let devices = request.devices;
        if !self
            .host
            .as_ref()
            .is_some_and(|h| h.capture(Command::Allow(request)))
        {
            return false;
        }
        // Show the access indicator immediately, even across a tab change
        // before the helper confirms that a device started.
        self.capture = Some(Capture {
            stage: Granted(devices),
            ..expected.clone()
        });
        true
    }

    pub fn decline_capture(&mut self) {
        if self.capture.as_ref().is_some_and(|c| !c.active())
            && let Some(c) = self.capture.take()
            && let Some(h) = &self.host
        {
            h.capture(Command::Cancel(c.id));
        }
    }

    pub(super) fn receive_capture(&mut self, event: Event) {
        if let Event::Asked(request) = &event
            && (self.capture_origin().as_ref() != Some(&request.origin)
                || !self
                    .capture
                    .as_ref()
                    .is_some_and(|c| c.matches(request) && c.stage == Listening))
        {
            if let Some(host) = &self.host {
                host.capture(Command::Cancel(request.id));
            }
            return;
        }
        if let Some(c) = &mut self.capture
            && !c.update(event)
        {
            self.capture = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_local_choice_can_turn_a_question_into_a_grant() {
        let id = CaptureId::MIN;
        let other = CaptureId::new(2).unwrap();
        let mut c = Capture {
            id,
            origin: "https://site.test".into(),
            stage: Starting,
        };
        let r = CaptureRequest {
            id,
            origin: c.origin.clone(),
            devices: Devices::Both,
        };
        c.update(Event::Asked(r.clone()));
        assert!(c.request().is_none());
        c.update(Event::Listening(id));
        c.update(Event::Asked(CaptureRequest {
            id: other,
            ..r.clone()
        }));
        c.update(Event::Asked(CaptureRequest {
            origin: "https://site.test:444".into(),
            ..r.clone()
        }));
        assert_eq!(c.stage, Listening);
        c.update(Event::Asked(r.clone()));
        c.update(Event::Granted(r.clone()));
        c.update(Event::InUse {
            id,
            devices: Devices::Camera,
        });
        assert_eq!(c.request(), Some(r.clone()));
        assert!(!c.active());
        c.stage = Granted(Devices::Both);
        assert!(c.active());
        assert!(c.request().is_none());
        c.update(Event::InUse {
            id,
            devices: Devices::Microphone,
        });
        assert_eq!(c.stage, Live(Devices::Microphone));
        assert!(c.update(Event::Ended(other)));
        assert!(!c.update(Event::Ended(id)));
    }
}
