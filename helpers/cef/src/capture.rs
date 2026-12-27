//! Single-use camera/mic consent. The browser has to opt this view in,
//! then approve the exact request. Never pass a blanket permission to CEF.
use super::{State, WebEvent};
use cef::*;
use mellow_surface::{
    CaptureCommand as Command, CaptureEvent as Event, CaptureId, CaptureRequest, Devices,
    capture_origin,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const LISTEN: Duration = Duration::from_secs(60);
const GESTURE: Duration = Duration::from_secs(3);
const DECIDE: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct Inbox {
    hidden: bool,
    last: Option<CaptureId>,
    offer: Option<Offer>,
    active: Option<CaptureId>,
}

#[derive(Eq, PartialEq)]
struct Document {
    frame: String,
    page: String,
    origin: String,
}

impl Document {
    fn current(browser: &Browser) -> Option<Self> {
        if browser.is_valid() == 0 || browser.is_loading() != 0 {
            return None;
        }
        let frame = browser.main_frame()?;
        if frame.is_main() == 0 || frame.is_valid() == 0 {
            return None;
        }
        let id = CefString::from(&frame.identifier()).to_string();
        let page = CefString::from(&frame.url()).to_string();
        let origin = capture_origin(&page)?;
        (!id.is_empty()).then_some(Self {
            frame: id,
            page,
            origin,
        })
    }
}

struct Offer {
    id: CaptureId,
    document: Document,
    started: Instant,
    input: Option<Instant>,
    pending: Option<Pending>,
}

struct Pending {
    request: CaptureRequest,
    since: Instant,
    mask: u32,
    callback: MediaAccessCallback,
}

impl Offer {
    fn expired(&self) -> bool {
        self.pending.as_ref().map_or_else(
            || self.started.elapsed() >= LISTEN,
            |p| p.since.elapsed() >= DECIDE,
        )
    }
}

fn devices(video: bool, audio: bool) -> Option<Devices> {
    match (video, audio) {
        (true, true) => Some(Devices::Both),
        (true, false) => Some(Devices::Camera),
        (false, true) => Some(Devices::Microphone),
        _ => None,
    }
}

fn bits(permission: MediaAccessPermissionTypes) -> u32 {
    // The Windows bindings expose a signed C enum. The callback takes
    // the same 32 bits as an unsigned mask on every target.
    u32::from_ne_bytes(permission.get_raw().to_ne_bytes())
}

fn requested(mask: u32) -> Option<Devices> {
    let video = bits(MediaAccessPermissionTypes::DEVICE_VIDEO_CAPTURE);
    let audio = bits(MediaAccessPermissionTypes::DEVICE_AUDIO_CAPTURE);
    if mask & !(video | audio) != 0 {
        return None;
    }
    devices(mask & video != 0, mask & audio != 0)
}

impl State {
    fn offer_capture(
        &self,
        browser: &Browser,
        frame: &Frame,
        origin: &CefString,
        mask: u32,
        callback: &MediaAccessCallback,
    ) -> Option<()> {
        let devices = requested(mask)?;
        let document = Document::current(browser)?;
        if frame.is_valid() == 0
            || frame.is_main() == 0
            || frame.is_focused() == 0
            || CefString::from(&frame.identifier()).to_string() != document.frame
            || capture_origin(&origin.to_string())? != document.origin
        {
            return None;
        }
        let mut inbox = self.capture.lock().unwrap();
        if inbox.hidden {
            return None;
        }
        let offer = inbox.offer.as_mut()?;
        if offer.pending.is_some()
            || offer.expired()
            || offer.document != document
            || offer.input.take()?.elapsed() >= GESTURE
        {
            return None;
        }
        let request = CaptureRequest {
            id: offer.id,
            origin: document.origin,
            devices,
        };
        offer.pending = Some(Pending {
            request: request.clone(),
            since: Instant::now(),
            mask,
            callback: callback.clone(),
        });
        drop(inbox);
        self.emit(WebEvent::Capture(Event::Asked(request)));
        Some(())
    }

    fn listen(&self, browser: &Browser, id: CaptureId, origin: &str) -> Option<()> {
        if !cfg!(any(target_os = "linux", target_os = "windows"))
            || !self.web
            || self.output.id.is_none()
            || self.tools.is_some()
        {
            return None;
        }
        let document = Document::current(browser)?;
        if document.origin != origin {
            return None;
        }
        let mut inbox = self.capture.lock().unwrap();
        if inbox.hidden
            || inbox.offer.is_some()
            || inbox.active.is_some()
            || inbox.last.is_some_and(|last| last >= id)
        {
            return None;
        }
        inbox.last = Some(id);
        inbox.offer = Some(Offer {
            id,
            document,
            started: Instant::now(),
            input: None,
            pending: None,
        });
        Some(())
    }

    pub(super) fn capture_command(&self, browser: &Browser, command: Command) {
        match command {
            Command::Listen { id, origin } => {
                let reply = if self.listen(browser, id, &origin).is_some() {
                    Event::Listening(id)
                } else {
                    let inbox = self.capture.lock().unwrap();
                    if inbox.active == Some(id) || inbox.offer.as_ref().is_some_and(|o| o.id == id)
                    {
                        return;
                    }
                    Event::Ended(id)
                };
                self.emit(WebEvent::Capture(reply));
            }
            Command::Allow(request) => {
                self.finish_offer(Some(request.id), Some((browser, request)))
            }
            Command::Cancel(id) => self.finish_offer(Some(id), None),
        }
    }

    fn finish_offer(&self, id: Option<CaptureId>, answer: Option<(&Browser, CaptureRequest)>) {
        let page = answer
            .as_ref()
            .and_then(|(browser, _)| Document::current(browser));
        let mut inbox = self.capture.lock().unwrap();
        let Some(offer) = inbox.offer.as_ref() else {
            return;
        };
        if id.is_some_and(|id| id != offer.id) {
            return;
        }
        let offer = inbox.offer.take().unwrap();
        let allowed = !inbox.hidden
            && !offer.expired()
            && page.as_ref() == Some(&offer.document)
            && answer.is_some_and(|(_, r)| offer.pending.as_ref().is_some_and(|p| p.request == r));
        if allowed {
            inbox.active = Some(offer.id);
        }
        drop(inbox);
        // CEF can call back into the display handler synchronously.
        if let Some(p) = offer.pending {
            if allowed {
                self.emit(WebEvent::Capture(Event::Granted(p.request)));
                if !self.failed.load(std::sync::atomic::Ordering::Acquire) {
                    p.callback.cont(p.mask);
                    return;
                }
                self.capture.lock().unwrap().active = None;
            }
            p.callback.cancel();
        }
        self.emit(WebEvent::Capture(Event::Ended(offer.id)));
    }

    pub(super) fn capture_status(&self, video: bool, audio: bool) {
        let mut inbox = self.capture.lock().unwrap();
        let Some(id) = inbox.active else { return };
        let event = if let Some(devices) = devices(video, audio) {
            Event::InUse { id, devices }
        } else {
            inbox.active = None;
            Event::Ended(id)
        };
        drop(inbox);
        self.emit(WebEvent::Capture(event));
    }
    pub(super) fn capture_input(&self) {
        let mut inbox = self.capture.lock().unwrap();
        if !inbox.hidden
            && let Some(o) = inbox.offer.as_mut()
            && o.pending.is_none()
        {
            o.input = Some(Instant::now());
        }
    }
    pub(super) fn expire_capture(&self) {
        if self
            .capture
            .lock()
            .unwrap()
            .offer
            .as_ref()
            .is_some_and(Offer::expired)
        {
            self.cancel_capture();
        }
    }
    pub(super) fn cancel_capture(&self) {
        self.finish_offer(None, None);
    }
    pub(super) fn hide_capture(&self, hidden: bool) {
        self.capture.lock().unwrap().hidden = hidden;
        if hidden {
            self.cancel_capture();
        }
    }
}

wrap_permission_handler! {
    pub(super) struct Permissions { state: Arc<State>, }
    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self, browser: Option<&mut Browser>, frame: Option<&mut Frame>,
            origin:Option<&CefString>, permissions:u32, callback:Option<&mut MediaAccessCallback>,
        ) -> i32 {
            if let Some(callback)=callback {
                if let (Some(browser),Some(frame),Some(origin))=(browser,frame,origin)
                    && self.state.offer_capture(browser,frame,origin,permissions,callback).is_some() {return 1;}
                callback.cancel();
            }
            self.state.emit(WebEvent::Refused);
            1
        }
        fn on_show_permission_prompt(
            &self, _browser:Option<&mut Browser>, _id:u64, _origin:Option<&CefString>, _permissions:u32,callback:Option<&mut PermissionPromptCallback>,
        ) -> i32 {
            if let Some(callback)=callback { callback.cont(PermissionRequestResult::DENY); }
            self.state.emit(WebEvent::Refused);
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn screen_capture_can_never_be_authorized_by_a_device_request() {
        let a = bits(MediaAccessPermissionTypes::DEVICE_AUDIO_CAPTURE);
        let v = bits(MediaAccessPermissionTypes::DEVICE_VIDEO_CAPTURE);
        let screen = bits(MediaAccessPermissionTypes::DESKTOP_VIDEO_CAPTURE);
        assert_eq!(requested(a), Some(Devices::Microphone));
        assert_eq!(requested(v), Some(Devices::Camera));
        assert_eq!(requested(v | a), Some(Devices::Both));
        for mask in [
            0,
            u32::MAX,
            screen,
            v | a | screen,
            a | 256,
            bits(MediaAccessPermissionTypes::DESKTOP_AUDIO_CAPTURE),
        ] {
            assert_eq!(requested(mask), None);
        }
    }
}
