//! Prove both kinds of filtering before the first user URL enters CEF.
//! This hidden browser has no route to a page, the wire protocol, or DNS.
//! Chromium may reload uBO once on first install before its listeners exist.
use super::*;

const ORIGIN: &str = "https://mellow-readiness.invalid";
const DOCUMENT: &str = r#"<!doctype html><meta charset="utf-8">
<div id="slot" class="ad-slot">Probe</div>
<script src="/ads/cbr.js"></script><script src="/normal.js"></script>
<script>
  addEventListener("load", () => {
    const start = performance.now();
    const slot = document.getElementById("slot");
    const verify = () => {
      if (window.control && !window.promoted && getComputedStyle(slot).display === "none") {
        document.title = "ready";
      } else if (performance.now() - start >= 300) {
        document.title = "retry";
      } else {
        setTimeout(verify, window.promoted ? 300 : 16);
      }
    };
    verify();
  });
</script>"#;

fn body(url: &str) -> Option<(&'static str, &'static [u8])> {
    match url.strip_prefix(ORIGIN)? {
        "/" => Some(("text/html", DOCUMENT.as_bytes())),
        "/normal.js" => Some(("text/javascript", b"window.control=true;")),
        "/ads/cbr.js" => Some(("text/javascript", b"window.promoted=true;")),
        _ => None,
    }
}

wrap_resource_handler! {
    struct Memory {
        mime: &'static str,
        data: Arc<Mutex<&'static [u8]>>,
    }
    impl ResourceHandler {
        fn open(&self, _request: Option<&mut Request>, handle: Option<&mut i32>,
            _callback: Option<&mut Callback>) -> i32 {
            let Some(handle) = handle else {return 0};
            *handle = 1;
            1
        }
        fn response_headers(&self, response: Option<&mut Response>, len: Option<&mut i64>,
            _redirect: Option<&mut CefString>) {
            if let (Some(response), Some(len)) = (response, len) {
                *len = self.data.lock().unwrap().len() as i64;
                response.set_status(200);
                response.set_mime_type(Some(&CefString::from(self.mime)));
                response.set_header_by_name(Some(&CefString::from("Cache-Control")),
                    Some(&CefString::from("no-store")), 1);
            }
        }
        fn read(&self, dest: *mut u8, capacity: i32, count: Option<&mut i32>,
            _callback: Option<&mut ResourceReadCallback>) -> i32 {
            let Some(count) = count else {return 0};
            *count = 0;
            let mut data = self.data.lock().unwrap();
            if capacity <= 0 || dest.is_null() || data.is_empty() {
                return 0;
            }
            let n = data.len().min(capacity as usize);
            // SAFETY: CEF supplies a writable buffer of capacity bytes valid
            // until the callback returns. The source is immutable static data.
            unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), dest, n); }
            *count = n as i32;
            *data = &data[n..];
            1
        }
    }
}

wrap_resource_request_handler! {
    struct Synthetic;
    impl ResourceRequestHandler {
        fn on_before_resource_load(&self, _browser:Option<&mut Browser>, _frame:Option<&mut Frame>,
            request:Option<&mut Request>, _callback:Option<&mut Callback>)->ReturnValue {
            if request.is_some_and(|r| body(&CefString::from(&r.url()).to_string()).is_some()) {
                ReturnValue::CONTINUE
            } else {
                ReturnValue::CANCEL
            }
        }
        fn resource_handler(&self,_browser:Option<&mut Browser>,_frame:Option<&mut Frame>,
            request:Option<&mut Request>)->Option<ResourceHandler>{
            let (mime, data) = body(&CefString::from(&request?.url()).to_string())?;
            Some(Memory::new(mime, Arc::new(Mutex::new(data))))
        }
    }
}

wrap_request_handler! {
    struct Offline;
    impl RequestHandler {
        fn resource_request_handler(&self, _browser:Option<&mut Browser>, _frame:Option<&mut Frame>,
            _request:Option<&mut Request>, _navigation:i32, _download:i32, _origin:Option<&CefString>,
            disable_default: Option<&mut i32>)->Option<ResourceRequestHandler>{
            if let Some(disable) = disable_default {
                *disable = 1;
            }
            Some(Synthetic::new())
        }
    }
}

wrap_render_handler! {
    struct Headless;
    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(rect) = rect {
                *rect = Rect {x: 0, y: 0, width: 160, height: 128};
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Loading,
    Retry,
    Ready,
    Closed,
}

wrap_display_handler! {
    struct ResultTitle { state: Arc<Mutex<Status>>, }
    impl DisplayHandler {
        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            let Some(frame) = browser.and_then(|b| b.main_frame()) else {return};
            if CefString::from(&frame.url()).to_string() != format!("{ORIGIN}/") {
                return;
            }
            let next = match title.map(ToString::to_string).as_deref() {
                Some("ready") => Status::Ready,
                Some("retry") => Status::Retry,
                _ => return,
            };
            *self.state.lock().unwrap() = next;
        }
    }
}

wrap_life_span_handler! {
    struct Closing { state: Arc<Mutex<Status>>, }
    impl LifeSpanHandler {
        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            *self.state.lock().unwrap() = Status::Closed;
        }
    }
}

wrap_client! {
    struct Check { state: Arc<Mutex<Status>>, }
    impl Client {
        fn render_handler(&self) -> Option<RenderHandler> { Some(Headless::new()) }
        fn request_handler(&self) -> Option<RequestHandler> { Some(Offline::new()) }
        fn display_handler(&self) -> Option<DisplayHandler> { Some(ResultTitle::new(self.state.clone())) }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> { Some(Closing::new(self.state.clone())) }
    }
}

pub(in crate::worker) fn check_ready(profile: &mut RequestContext) -> Result<()> {
    let state = Arc::new(Mutex::new(Status::Loading));
    let info = WindowInfo {
        windowless_rendering_enabled: 1,
        runtime_style: RuntimeStyle::ALLOY,
        ..Default::default()
    };
    let browser = browser_host_create_browser_sync(
        Some(&info),
        Some(&mut Check::new(state.clone())),
        Some(&CefString::from(ORIGIN)),
        Some(&BrowserSettings::default()),
        None,
        Some(profile),
    )
    .context("Chromium couldn’t start the uBlock Origin check.")?;
    let host = browser
        .host()
        .context("Chromium couldn’t open the test view.")?;
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut passed = false;
    let mut last_attempt = Instant::now();
    let mut patience = Duration::from_millis(500);
    while Instant::now() < deadline {
        pump::run();
        let status = *state.lock().unwrap();
        match status {
            Status::Closed => break,
            Status::Ready if super::status(&browser).is_some() => {
                passed = API.get().is_some_and(status::Api::bind);
                break;
            }
            // On first install the extension reload can also interrupt a
            // pending request. Never treat a missing title as success. Look
            // again soon, and give a slow machine more time after that.
            Status::Loading if last_attempt.elapsed() < patience => {}
            _ => {
                if status == Status::Loading {
                    patience = (patience * 2).min(Duration::from_secs(2));
                }
                *state.lock().unwrap() = Status::Loading;
                browser.reload_ignore_cache();
                last_attempt = Instant::now();
            }
        }
        thread::sleep(Duration::from_millis(3));
    }
    if *state.lock().unwrap() != Status::Closed {
        host.close_browser(1);
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    while *state.lock().unwrap() != Status::Closed && Instant::now() < deadline {
        pump::run();
        thread::sleep(Duration::from_millis(2));
    }
    ensure!(
        *state.lock().unwrap() == Status::Closed && passed,
        "uBlock Origin didn’t pass the startup check. No tabs were loaded."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_three_static_resources_are_served() {
        for path in ["/", "/normal.js", "/ads/cbr.js"] {
            assert!(body(&format!("{ORIGIN}{path}")).is_some());
        }
        for path in [
            "",
            ".example.net/",
            "/normal.js?q=1",
            "/favicon.ico",
            "@example.net/",
        ] {
            assert!(body(&format!("{ORIGIN}{path}")).is_none());
        }
    }
}
