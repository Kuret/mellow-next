//! Allow recent WebKit cookie changes to reach disk before process exit.
//! Only persistent stores are observed. Nothing reads or copies a cookie.
use objc2::{MainThreadOnly, define_class, msg_send, rc::Retained, runtime::ProtocolObject};
use objc2_foundation::{MainThreadMarker, NSObject, NSObjectProtocol};
use objc2_web_kit::{WKHTTPCookieStore, WKHTTPCookieStoreObserver, WKWebsiteDataStore};
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

// WebKit has no public flush operation. On macOS 27.2 a change visible
// to JavaScript could still be lost on exit 1.8 s later. Count from
// the last notification. Apply the grace only on exit, never on lock.
const GRACE: Duration = Duration::from_secs(3);

thread_local! {
    static LAST_CHANGE: Cell<Option<Instant>> = const { Cell::new(None) };
}

define_class!(
    // SAFETY: Stateless NSObject subclass confined to the AppKit thread.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "MellowWebKitCookieObserver"]
    struct Observer;

    unsafe impl NSObjectProtocol for Observer {}

    // SAFETY: This is the public observer's main-thread callback signature.
    unsafe impl WKHTTPCookieStoreObserver for Observer {
        #[unsafe(method(cookiesDidChangeInCookieStore:))]
        fn changed(&self, _store: &WKHTTPCookieStore) {
            LAST_CHANGE.set(Some(Instant::now()));
        }
    }
);

pub(in crate::page) struct Watch {
    cookies: Retained<WKHTTPCookieStore>,
    observer: Retained<Observer>,
}

impl Watch {
    pub(in crate::page) fn new(mtm: MainThreadMarker, data: &WKWebsiteDataStore) -> Self {
        // SAFETY: Both objects live on the main thread. WebKit does not
        // retain the observer, so keep it until after removal in Drop.
        unsafe {
            let observer: Retained<Observer> = msg_send![Observer::alloc(mtm), init];
            let cookies = data.httpCookieStore();
            cookies.addObserver(ProtocolObject::from_ref(&*observer));
            Self { cookies, observer }
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // SAFETY: Both retained objects are still alive on the same thread.
        unsafe {
            self.cookies
                .removeObserver(ProtocolObject::from_ref(&*self.observer))
        };
    }
}

fn remaining(last: Option<Instant>, now: Instant) -> Option<Duration> {
    last.map(|change| GRACE.saturating_sub(now.saturating_duration_since(change)))
}

/// Run on the AppKit thread after dropping the windows. The clock
/// continues while any other engine helpers finish their own writes.
/// The site data check also requires a notification from its fresh stores.
pub fn finish_cookie_writes() -> bool {
    let Some(delay) = remaining(LAST_CHANGE.take(), Instant::now()) else {
        return false;
    };
    if !delay.is_zero() {
        std::thread::sleep(delay);
    }
    true
}

#[test]
fn quit_allows_only_the_unelapsed_part_of_the_last_write() {
    let changed = Instant::now();
    assert_eq!(remaining(None, changed), None);
    assert_eq!(remaining(Some(changed), changed), Some(GRACE));
    let busy = Duration::from_secs(1);
    assert_eq!(remaining(Some(changed), changed + busy), Some(GRACE - busy));
    assert_eq!(
        remaining(Some(changed), changed + GRACE + busy),
        Some(Duration::ZERO)
    );
}
