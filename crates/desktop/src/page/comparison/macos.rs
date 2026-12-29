//! Native WKWebView under GPUI for the compiled trail guide only. This
//! main-thread view has no connection to ordinary adapters, files or sync.
use super::{Action, Command, Event, Key, Point, Reason, Web};
use block2::RcBlock;
use gpui::{App, NativeView, Window};
use mellow_host::compare::{Probe, Reply};
use objc2::{ClassType, MainThreadOnly, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
use objc2_foundation::{
    MainThreadMarker, NSBundle, NSError, NSPoint, NSProcessInfo, NSRect, NSString, NSURL,
};
use objc2_web_kit::{WKContentWorld, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore};
use std::{
    cell::{Cell, OnceCell},
    num::NonZeroU32,
    ptr::NonNull,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, sync_channel},
    },
};

enum Note {
    Visible(u64, bool),
    Event(Event),
    Done,
    Failed,
}

pub(super) struct Guide {
    view: Retained<WKWebView>,
    appkit: OnceCell<NativeView>,
    address: String,
    send: SyncSender<Note>,
    receive: Receiver<Note>,
    failed: Arc<AtomicBool>,
    generation: u64,
    measuring: bool,
    visible: bool,
    reported: bool,
    check_title: Option<String>,
    down: Cell<bool>,
    serial: Cell<isize>,
}

impl Guide {
    pub(super) fn new(address: &str) -> Option<Self> {
        // The same exact address is used as the label of Ladybird's copy.
        // Never ask WebKit to fetch it. Both engines have an embedded image.
        mellow_host::guide::port(address)?;
        let mtm = MainThreadMarker::new()?;
        let base = NSURL::URLWithString(&NSString::from_str(address))?;
        let html =
            NSString::from_str(&mellow_probe::guide::embed(mellow_host::guide::verifying())?);
        // SAFETY: Create an unattached view on the main thread. The private
        // data store and the immutable built-in document outlive these calls.
        let view = unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
            let view = WKWebView::initWithFrame_configuration(
                WKWebView::alloc(mtm),
                NSRect::ZERO,
                &config,
            );
            view.loadHTMLString_baseURL(&html, Some(&base))?;
            view
        };
        let (send, receive) = sync_channel(64);
        Some(Self {
            view,
            appkit: OnceCell::new(),
            address: address.to_owned(),
            send,
            receive,
            failed: Arc::default(),
            generation: 1,
            measuring: false,
            visible: false,
            reported: false,
            check_title: mellow_host::guide::verifying().then(String::new),
            down: Cell::new(false),
            serial: Cell::new(0),
        })
    }

    pub(super) fn mount(&self, w: &mut Window, cx: &mut App) -> Option<NativeView> {
        if self.appkit.get().is_none() {
            // SAFETY: GPUI takes a reference to the live NSView and owns
            // layout and visibility. This is the only attachment site.
            let view = unsafe { NativeView::new(NonNull::from(&*self.view).cast(), w, cx) };
            if let Ok(view) = view {
                let _ = self.appkit.set(view);
            } else {
                self.failed.store(true, Ordering::Release);
            }
        }
        self.appkit.get().cloned()
    }

    pub(super) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.measuring = false;
        self.visible = false;
    }

    // The local DOM query runs outside the page’s JavaScript world.
    // The callback owns its channel, never the view or its parent window.
    fn evaluate(&self, script: &str, then: impl Fn(&str) -> Note + Send + Sync + 'static) {
        let send = self.send.clone();
        let failed = self.failed.clone();
        let completion = RcBlock::new(move |value: *mut AnyObject, err: *mut NSError| {
            // SAFETY: WebKit lends the block an optional Objective-C value
            // for the duration of this call. Accept only bounded strings.
            let result = unsafe { value.as_ref() }
                .filter(|_| err.is_null())
                .and_then(|v| v.downcast_ref::<NSString>())
                .filter(|s| s.length() <= 1024)
                .map(|s| then(&s.to_string()))
                .unwrap_or(Note::Failed);
            if !matches!(result, Note::Done) && send.try_send(result).is_err() {
                failed.store(true, Ordering::Release);
            }
        });
        // SAFETY: WKWebView retains the completion handler while pending.
        unsafe {
            let world = WKContentWorld::defaultClientWorld(self.view.mtm());
            self.view
                .evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                    &NSString::from_str(script),
                    None,
                    &world,
                    Some(&completion),
                );
        }
    }

    fn version() -> String {
        // SAFETY: WKWebView is a public class in the linked WebKit framework.
        let bundle = unsafe { NSBundle::bundleForClass(WKWebView::class()) };
        for key in ["CFBundleShortVersionString", "CFBundleVersion"] {
            if let Some(value) = bundle.objectForInfoDictionaryKey(&NSString::from_str(key))
                && let Some(s) = value.downcast_ref::<NSString>()
                && (1..=64).contains(&s.length())
            {
                return s.to_string();
            }
        }
        "WKWebView".into()
    }

    pub(super) fn poll(
        &mut self,
        lane: usize,
        events: &mut Vec<(usize, Event)>,
        size: gpui::Size<gpui::Pixels>,
    ) -> bool {
        for note in self.receive.try_iter() {
            match note {
                Note::Visible(generation, ready) if generation == self.generation => {
                    self.visible = ready;
                    self.measuring = false;
                    if ready && !self.reported {
                        self.reported = true;
                        events.push((lane, Event::Version(Self::version())));
                        events.push((
                            lane,
                            Event::Address {
                                url: self.address.clone(),
                                share: true,
                                same_document: false,
                            },
                        ));
                        events.push((
                            lane,
                            Event::Loading {
                                running: false,
                                back: false,
                                forward: false,
                            },
                        ));
                    }
                }
                Note::Event(event) => events.push((lane, event)),
                Note::Failed => self.failed.store(true, Ordering::Release),
                _ => {}
            }
        }
        if self.failed.load(Ordering::Acquire) {
            events.push((
                lane,
                Event::Failure {
                    url: self.address.clone(),
                    code: -1,
                },
            ));
            return false;
        }
        if self.visible
            && let Some(last) = &mut self.check_title
        {
            // SAFETY: this is our own main-thread, embedded guide.
            if let Some(title) = unsafe { self.view.title() }
                && title.length() <= 256
                && *last != title.to_string()
            {
                *last = title.to_string();
                events.push((
                    lane,
                    Event::Title {
                        url: self.address.clone(),
                        title: last.clone(),
                    },
                ));
            }
        }
        if self.visible
            || self.measuring
            || self.appkit.get().is_none()
            || self.view.window().is_none()
        {
            return self.visible;
        }
        let bounds = self.view.bounds().size;
        // SAFETY: Read the loading state only from the main-thread owner.
        if bounds.width < 1.
            || bounds.height < 1.
            || (bounds.width - f64::from(f32::from(size.width))).abs() > 1.5
            || (bounds.height - f64::from(f32::from(size.height))).abs() > 1.5
            || unsafe { self.view.isLoading() }
        {
            return false;
        }
        self.measuring = true;
        let generation = self.generation;
        let address = self.address.clone();
        self.evaluate(
            "document.readyState === 'complete' && document.images[0]?.naturalWidth > 0 && innerWidth && innerHeight ? document.URL : ''",
            move |url| if url.is_empty() || url == address { Note::Visible(generation, !url.is_empty()) } else { Note::Failed }
        );
        false
    }

    pub(super) fn pulse(&self, id: NonZeroU32) {
        let address = self.address.clone();
        self.evaluate("document.URL", move |url| {
            if url == address {
                Note::Event(Event::Pulse(id))
            } else {
                Note::Failed
            }
        });
    }

    fn inspect(&self, query: Probe) {
        self.evaluate(&query.expression(), move |s| {
            let answer = Reply::parse(s)
                .filter(|r| r.id() == query.id)
                .unwrap_or_else(|| Reply::stopped(query.id, Reason::Interrupted));
            Note::Event(Event::Compared(answer))
        });
    }

    pub(super) fn web(&self, action: &Web) {
        match action {
            Web::Compare(q) => self.inspect(*q),
            Web::Leave => self.leave(false),
            Web::Zoom(n) => {
                // SAFETY: Bounded page zoom on our own main-thread view.
                unsafe { self.view.setPageZoom(f64::from((*n).clamp(50, 200)) / 100.) };
            }
            _ => {}
        }
    }

    pub(super) fn send(&self, command: Command) {
        match command {
            Command::Inspect(q) => self.inspect(q),
            Command::Cancel => self.leave(true),
            Command::Deliver(gesture) => {
                if !self.visible || !self.deliver(gesture.at, gesture.action) {
                    self.failed.store(true, Ordering::Release);
                }
            }
        }
    }
}

impl Drop for Guide {
    fn drop(&mut self) {
        // SAFETY: Stop loading before dropping this view on the UI thread.
        unsafe { self.view.stopLoading() }
    }
}
impl Guide {
    fn deliver(&self, at: Point, action: Action) -> bool {
        let bounds = self.view.bounds();
        let size = bounds.size;
        let (x, y) = at.pixels(size.width, size.height);
        let y = if self.view.isFlipped() {
            y
        } else {
            size.height - y
        };
        let local = NSPoint::new(bounds.origin.x + x, bounds.origin.y + y);
        match action {
            Action::Press => self.mouse(local, NSEventType::LeftMouseDown),
            Action::Release => self.mouse(local, NSEventType::LeftMouseUp),
            Action::Motion => self.motion(local),
            Action::Navigation(key) => self.navigate(key),
            Action::Wheel { dx, dy } => {
                let script = format!(
                    "String(({})(document,{},{},{dx},{dy}))",
                    include_str!("native-scroll.js"),
                    at.x,
                    at.y
                );
                self.evaluate(&script, |ok| {
                    if ok == "true" {
                        Note::Done
                    } else {
                        Note::Event(Event::InputInterrupted)
                    }
                });
                true
            }
        }
    }

    fn motion(&self, local: NSPoint) -> bool {
        let kind = if self.down.get() {
            NSEventType::LeftMouseDragged
        } else {
            NSEventType::MouseMoved
        };
        self.mouse(local, kind)
    }

    fn leave(&self, cancel: bool) {
        let outside = NSPoint::new(-20., -20.);
        self.motion(outside);
        if cancel && self.down.get() {
            self.mouse(outside, NSEventType::LeftMouseUp);
        }
    }

    // Deliver to just this view. Never post events to the window, the
    // application or the global event queue.
    fn mouse(&self, local: NSPoint, kind: NSEventType) -> bool {
        let Some(window) = self.view.window() else {
            return false;
        };
        let serial = self.serial.get().wrapping_add(1);
        self.serial.set(serial);
        let click = matches!(kind, NSEventType::LeftMouseDown | NSEventType::LeftMouseUp);
        let Some(event) = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind, self.view.convertPoint_toView(local, None),
            NSEventModifierFlags::empty(), NSProcessInfo::processInfo().systemUptime(),
            window.windowNumber(), None, serial, isize::from(click),
            if kind == NSEventType::LeftMouseDown { 1. } else { 0. },
        ) else { return false };
        match kind {
            NSEventType::MouseMoved => self.view.mouseMoved(&event),
            NSEventType::LeftMouseDown => {
                self.down.set(true);
                self.view.mouseDown(&event);
            }
            NSEventType::LeftMouseDragged => self.view.mouseDragged(&event),
            NSEventType::LeftMouseUp => {
                if self.down.replace(false) {
                    self.view.mouseUp(&event);
                }
            }
            _ => return false,
        }
        true
    }

    fn navigate(&self, key: Key) -> bool {
        let Some(window) = self.view.window() else {
            return false;
        };
        let (code, ch) = match key {
            Key::Tab => (48, "\t"),
            Key::BackTab => (48, "\u{19}"),
            Key::Left => (123, "\u{f702}"),
            Key::Right => (124, "\u{f703}"),
            Key::Down => (125, "\u{f701}"),
            Key::Up => (126, "\u{f700}"),
            Key::Home => (115, "\u{f729}"),
            Key::End => (119, "\u{f72b}"),
        };
        let flags = match key {
            Key::Tab => NSEventModifierFlags::empty(),
            Key::BackTab => NSEventModifierFlags::Shift,
            _ => NSEventModifierFlags::Function,
        };
        let characters = NSString::from_str(ch);
        let unmodified = NSString::from_str(if key == Key::BackTab { "\t" } else { ch });
        for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
            let Some(event) = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                kind, NSPoint::ZERO, flags, NSProcessInfo::processInfo().systemUptime(),
                window.windowNumber(), None, &characters, &unmodified, false, code,
            ) else { return false };
            if kind == NSEventType::KeyDown {
                self.view.keyDown(&event);
            } else {
                self.view.keyUp(&event);
            }
        }
        true
    }
}
