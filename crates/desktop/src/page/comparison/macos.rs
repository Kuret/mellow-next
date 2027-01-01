//! Native WKWebView under GPUI for disposable comparisons. This
//! main-thread view has no connection to ordinary adapters, files or sync.
#[cfg(feature = "mac-webkit")]
use crate::page::webkit::navigation;
#[cfg(feature = "mac-webkit")]
mod sites;
mod snapshot;
use super::{Action, Command, Event, Key, Point, Reason, Web};
use block2::RcBlock;
use gpui::{App, NativeView, Window};
use mellow_host::compare::{Probe, Reply};
use objc2::{MainThreadOnly, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSTrackingAreaOptions};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSError, NSPoint, NSProcessInfo, NSRect, NSString, NSURL,
};
use objc2_web_kit::{WKContentWorld, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore};
#[cfg(feature = "mac-webkit")]
pub use sites::check_webkit_sites;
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
    Visible(bool),
    Event(Event),
    Failed,
}

pub(super) struct NativePane {
    view: Retained<WKWebView>,
    #[cfg(feature = "mac-webkit")]
    network: Option<navigation::Network>,
    #[cfg(feature = "mac-webkit")]
    stamp: u64,
    same_document: bool,
    appkit: OnceCell<NativeView>,
    address: String,
    send: SyncSender<(u64, Note)>,
    receive: Receiver<(u64, Note)>,
    failed: Arc<AtomicBool>,
    generation: u64,
    measuring: bool,
    visible: bool,
    reported: bool,
    check_title: Option<String>,
    down: Cell<bool>,
    serial: Cell<isize>,
}

impl NativePane {
    pub(super) fn new(address: &str, embedded: bool) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        // SAFETY: Create a separate store on the application thread before
        // constructing the view. Never fall back to the default store.
        let config = unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            let store = WKWebsiteDataStore::nonPersistentDataStore(mtm);
            if store.isPersistent() {
                return None;
            }
            config.setWebsiteDataStore(&store);
            config
        };
        #[cfg(feature = "mac-webkit")]
        let network = if embedded {
            None
        } else {
            Some(navigation::Network::prepare(&config, address, mtm)?)
        };
        #[cfg(not(feature = "mac-webkit"))]
        if !embedded {
            return None;
        }
        // SAFETY: The configuration has a separate, nonpersistent store.
        let view = unsafe {
            WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), NSRect::ZERO, &config)
        };
        crate::page::webkit::apply_color_scheme(&view);
        if embedded {
            // Never fetch the URL label of Ladybird’s embedded guide.
            mellow_host::guide::port(address)?;
            let base = NSURL::URLWithString(&NSString::from_str(address))?;
            let html =
                NSString::from_str(&mellow_probe::guide::embed(mellow_host::guide::verifying())?);
            // SAFETY: The compiled page is the only HTML supplied here.
            unsafe { view.loadHTMLString_baseURL(&html, Some(&base))? };
        }
        #[cfg(feature = "mac-webkit")]
        if let Some(network) = &network {
            network.bind(&view);
        }
        let (send, receive) = sync_channel(64);
        Some(Self {
            view,
            #[cfg(feature = "mac-webkit")]
            network,
            #[cfg(feature = "mac-webkit")]
            stamp: 0,
            same_document: false,
            appkit: OnceCell::new(),
            address: address.to_owned(),
            send,
            receive,
            failed: Arc::default(),
            generation: 1,
            measuring: false,
            visible: false,
            reported: false,
            check_title: None,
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

    #[cfg(any(feature = "ladybird-guide", feature = "mac-webkit"))]
    pub(super) fn watch_guide(&mut self) {
        self.check_title.get_or_insert_with(String::new);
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
        let generation = self.generation;
        let failed = self.failed.clone();
        let completion = RcBlock::new(move |value: *mut AnyObject, err: *mut NSError| {
            // SAFETY: WebKit lends the block an optional Objective-C value
            // for the duration of this call. Accept only bounded strings.
            let result = unsafe { value.as_ref() }
                .filter(|_| err.is_null())
                .and_then(|v| v.downcast_ref::<NSString>())
                .filter(|s| s.length() <= mellow_address::MAX_ADDRESS)
                .map(|s| then(&s.to_string()))
                .unwrap_or(Note::Failed);
            if send.try_send((generation, result)).is_err() {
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

    #[cfg(feature = "mac-webkit")]
    pub(super) fn preparing_filters(&self) -> bool {
        self.network
            .as_ref()
            .is_some_and(navigation::Network::preparing_filters)
    }

    pub(super) fn poll(
        &mut self,
        lane: usize,
        events: &mut Vec<(usize, Event)>,
        size: gpui::Size<gpui::Pixels>,
    ) -> bool {
        #[cfg(feature = "mac-webkit")]
        if self.network.is_some() && self.poll_network(lane, events).is_err() {
            self.failed.store(true, Ordering::Release);
        }
        for (generation, note) in self.receive.try_iter() {
            if generation != self.generation {
                continue;
            }
            match note {
                Note::Visible(ready) => {
                    self.visible = ready;
                    self.measuring = false;
                    if ready && !self.reported {
                        self.reported = true;
                        events.push((lane, Event::Version(crate::page::webkit::version())));
                        events.push((
                            lane,
                            Event::Address {
                                url: self.address.clone(),
                                share: true,
                                same_document: self.same_document,
                            },
                        ));
                        events.push((
                            lane,
                            Event::Loading {
                                running: false,
                                // SAFETY: Query our own WKWebView on the main thread.
                                back: !self.embedded() && unsafe { self.view.canGoBack() },
                                forward: !self.embedded() && unsafe { self.view.canGoForward() },
                            },
                        ));
                    }
                }
                Note::Event(event) => events.push((lane, event)),
                Note::Failed => self.failed.store(true, Ordering::Release),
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
        #[cfg(feature = "mac-webkit")]
        if self.network.as_ref().is_some_and(|n| !n.ready()) {
            return false;
        }
        if self.visible
            && let Some(last) = &mut self.check_title
        {
            // SAFETY: read only the title of the built-in test page.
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
        let address = self.address.clone();
        let script = if self.embedded() {
            "document.readyState === 'complete' && document.images[0]?.naturalWidth > 0 && innerWidth && innerHeight ? document.URL : ''"
        } else {
            "document.readyState === 'complete' && innerWidth && innerHeight ? document.URL : ''"
        };
        self.evaluate(script, move |url| {
            if url.is_empty() || url == address {
                Note::Visible(!url.is_empty())
            } else {
                Note::Failed
            }
        });
        false
    }

    fn embedded(&self) -> bool {
        #[cfg(feature = "mac-webkit")]
        return self.network.is_none();
        #[cfg(not(feature = "mac-webkit"))]
        true
    }

    #[cfg(feature = "mac-webkit")]
    fn poll_network(&mut self, lane: usize, events: &mut Vec<(usize, Event)>) -> Result<(), ()> {
        let network = self.network.as_mut().ok_or(())?;
        network.advance(&self.view)?;
        if network.refused() {
            events.push((lane, Event::Refused));
        }
        let stamp = network.stamp();
        let address = if network.ready() {
            Some(network.committed(&self.view).ok_or(())?)
        } else {
            None
        };
        let reloaded = stamp != self.stamp;
        if reloaded || address.as_ref().is_some_and(|url| url != &self.address) {
            self.stamp = stamp;
            self.invalidate();
            self.same_document = !reloaded && self.reported;
            self.reported = false;
            self.down.set(false);
            if let Some(address) = address {
                self.address = address;
            }
            events.push((
                lane,
                Event::Loading {
                    running: true,
                    back: false,
                    forward: false,
                },
            ));
        }
        Ok(())
    }

    fn current(&self) -> bool {
        #[cfg(feature = "mac-webkit")]
        if let Some(network) = &self.network {
            // SAFETY: Never replay a checked event into a provisional page.
            return network.stamp() == self.stamp
                && !unsafe { self.view.isLoading() }
                && network.committed(&self.view).as_deref() == Some(self.address.as_str());
        }
        true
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
            Web::Compare(q) => self.inspect(q.clone()),
            #[cfg(feature = "mac-webkit")]
            Web::Load(url) if !self.embedded() => {
                if self
                    .network
                    .as_ref()
                    .and_then(|n| n.load(&self.view, url))
                    .is_none()
                {
                    self.failed.store(true, Ordering::Release);
                }
            }
            Web::Back | Web::Forward if !self.embedded() && self.current() => {
                // SAFETY: Stay in this view's private list. The network
                // delegate still validates each navigation.
                unsafe {
                    if matches!(action, Web::Forward) {
                        self.view.goForward();
                    } else {
                        self.view.goBack();
                    }
                }
            }
            Web::Leave => self.leave(false),
            Web::Zoom(n) => {
                // SAFETY: Bounded page zoom on our own main-thread view.
                unsafe { self.view.setPageZoom(f64::from((*n).clamp(50, 200)) / 100.) };
            }
            _ => {}
        }
    }

    /// Input with an answer belongs to the page that gave it. It only goes
    /// to that page, and the comparison hears about it when it did not.
    pub(super) fn send(&self, command: Command, answer: Option<NonZeroU32>) {
        match command {
            Command::Inspect(q) => self.inspect(q),
            Command::Cancel | Command::Slide { .. } => self.leave(true),
            Command::Deliver(gesture) => {
                let took =
                    self.current() && self.visible && self.deliver(gesture.at, gesture.action);
                if !took {
                    if self.down.get() {
                        self.leave(true);
                    }
                    self.report(answer.map_or(Event::InputInterrupted, Event::Dropped));
                }
            }
        }
    }

    /// Keystrokes that belong to an answer. This pane takes none.
    pub(super) fn refuse(&self, answer: NonZeroU32) {
        self.report(Event::Dropped(answer));
    }

    fn report(&self, event: Event) {
        if self
            .send
            .try_send((self.generation, Note::Event(event)))
            .is_err()
        {
            self.failed.store(true, Ordering::Release);
        }
    }
}

impl Drop for NativePane {
    fn drop(&mut self) {
        #[cfg(feature = "mac-webkit")]
        if let Some(network) = &self.network {
            network.close();
        }
        // SAFETY: Stop loading before dropping this view on the UI thread.
        unsafe {
            self.view.stopLoading();
            #[cfg(feature = "mac-webkit")]
            if self.network.is_some() {
                self.view.setUIDelegate(None);
                self.view.setNavigationDelegate(None);
            }
        }
    }
}
impl NativePane {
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
            Action::Wheel { dx, dy } | Action::Glide { dx, dy } => {
                self.wheel(local, dx, dy).is_some()
            }
            // The app sends the keystroke that a ticket stands for. This
            // pane takes none, so there is nothing to interrupt.
            Action::Typed(_) => true,
        }
    }

    // Like WebKit's Mac test runner, deliver directly to the target view.
    // Never post the event or move the system pointer.
    fn wheel(&self, local: NSPoint, dx: i16, dy: i16) -> Option<()> {
        use objc2_app_kit::NSScreen;
        use objc2_core_graphics::{CGEvent, CGEventFlags, CGScrollEventUnit};
        let mtm = MainThreadMarker::new()?;
        let window = self.view.window()?;
        let at = self.view.convertPoint_toView(local, None);
        // A CGEvent wrapped in NSEvent has no associated window. WebKit
        // reads locationInWindow in AppKit points, with the opposite Y axis
        // to Quartz. Use the first screen's height even on other displays.
        let height = NSScreen::screens(mtm).firstObject()?.frame().size.height;
        let x = -i32::from(dx);
        let y = -i32::from(dy);
        let scroll = CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 2, y, x, 0)?;
        CGEvent::set_flags(Some(&scroll), CGEventFlags::empty());
        CGEvent::set_location(Some(&scroll), NSPoint::new(at.x, height - at.y));
        let event = NSEvent::eventWithCGEvent(&scroll)?;
        // Reject a conversion to line steps, a different pane or a shifted
        // point. Let the comparison pause rather than scrolling a neighbour.
        let pos = event.locationInWindow();
        let hit = (pos.x - at.x).abs() <= 0.5 && (pos.y - at.y).abs() <= 0.5;
        if event.r#type() != NSEventType::ScrollWheel
            || event
                .window(mtm)
                .is_some_and(|w| w.windowNumber() != window.windowNumber())
            || !event.hasPreciseScrollingDeltas()
            || event.scrollingDeltaX() != f64::from(x)
            || event.scrollingDeltaY() != f64::from(y)
            || !hit
        {
            return None;
        }
        self.view.scrollWheel(&event);
        Some(())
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
        if self.down.get() {
            self.motion(outside);
            if cancel {
                self.mouse(outside, NSEventType::LeftMouseUp);
            }
        } else if let Some(window) = self.view.window()
            && let Some(owner) = self.tracker(NSTrackingAreaOptions::MouseEnteredAndExited)
        {
            // SAFETY: An exit from this window with no tracking user data.
            unsafe {
                if let Some(event) = NSEvent::enterExitEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_trackingNumber_userData(
                    NSEventType::MouseExited, self.view.convertPoint_toView(outside, None),
                    NSEventModifierFlags::empty(), NSProcessInfo::processInfo().systemUptime(),
                    window.windowNumber(), None, self.serial.get(), 0, std::ptr::null_mut(),
                ) {
                    let _: () = objc2::msg_send![&*owner, mouseExited: &*event];
                }
            }
        }
    }

    // WebKit registers a separate AppKit mouse tracker on its view.
    fn tracker(&self, events: NSTrackingAreaOptions) -> Option<Retained<AnyObject>> {
        self.view
            .trackingAreas()
            .iter()
            .filter(|area| {
                area.options()
                    .contains(events | NSTrackingAreaOptions::MouseMoved)
            })
            .find_map(|area| area.owner())
    }

    fn hover(&self, event: &NSEvent) -> Option<()> {
        let owner = self.tracker(NSTrackingAreaOptions::MouseMoved)?;
        let content = self.view.window()?.contentView()?;
        // The transparent GPUI input layer normally wins hit testing so a
        // physical gesture never reaches WebKit before the comparison checks
        // it. The tracking owner also hit-tests the replayed event. Put this
        // pane first only for that synchronous call, without detaching it,
        // moving the pointer or posting anything to the window.
        let original = content.subviews();
        let mut order = original.to_vec();
        let index = order.iter().position(|v| self.view.isDescendantOf(v))?;
        let container = order.remove(index);
        order.push(container);
        content.setSubviews(&NSArray::from_retained_slice(&order));
        // SAFETY: An owner registered for NSTrackingMouseMoved accepts
        // mouseMoved: with the current NSEvent on the AppKit thread.
        unsafe {
            let _: () = objc2::msg_send![&*owner, mouseMoved: event];
        }
        content.setSubviews(&original);
        Some(())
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
            NSEventType::MouseMoved => return self.hover(&event).is_some(),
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
