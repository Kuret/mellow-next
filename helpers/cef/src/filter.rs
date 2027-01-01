use super::*;
use mellow_blocking::{Kind, Query, Verdict};
use mellow_surface::Hit;
use std::collections::{BTreeMap, VecDeque};

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn updates_do_not_retarget_a_document_or_its_redirects() {
        let mut pages = Pages::<u64>::default();
        pages.next = Some(1);
        assert_eq!(pages.start(91, false), Some(1));
        pages.next = Some(2);
        assert_eq!(pages.start(91, true), Some(1));
        pages.response(91);
        assert_eq!(pages.active, Some(1));
        assert_eq!(pages.start(92, false), Some(2));
        assert_eq!(pages.active, Some(1));
        pages.response(92);
        assert_eq!(pages.active, Some(2));
    }

    #[test]
    fn only_changed_totals_follow_the_address() {
        let now = Instant::now();
        let mut reports = Reports::default();
        reports.reset();
        reports.hit(1, "https://ads.example/a", Kind::Image);
        assert!(reports.take(now, true).is_none());
        reports.address();
        let Some(WebEvent::Filtering {
            blocked: 1, recent, ..
        }) = reports.take(now, true)
        else {
            panic!()
        };
        assert_eq!(recent[0].count, 1);
        reports.hit(1, "https://ads.example/b", Kind::Image);
        assert!(reports.take(now, true).is_none());
        let Some(WebEvent::Filtering {
            blocked: 2, recent, ..
        }) = reports.take(now + Duration::from_millis(250), true)
        else {
            panic!()
        };
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].count, 2);
        reports.hit(1, "https://old.example/", Kind::Image);
        reports.reset();
        reports.address();
        reports.hit(1, "https://late.example/", Kind::Image);
        let Some(WebEvent::Filtering {
            blocked: 0, recent, ..
        }) = reports.take(now + Duration::from_secs(1), false)
        else {
            panic!()
        };
        assert!(recent.is_empty());
    }
}

// The IO thread sees the final response before Blink can request a subresource.
// Preserve the snapshot selected at request time, including through redirects.
struct Pages<T> {
    next: Option<T>,
    pending: Option<(u64, T)>,
    active: Option<T>,
}
impl<T> Default for Pages<T> {
    fn default() -> Self {
        Self {
            next: None,
            pending: None,
            active: None,
        }
    }
}
impl<T: Clone> Pages<T> {
    fn start(&mut self, id: u64, redirect: bool) -> Option<T> {
        if redirect
            && let Some((prior, p)) = &self.pending
            && *prior == id
        {
            return Some(p.clone());
        }
        let p = self.next.clone()?;
        self.pending = Some((id, p.clone()));
        Some(p)
    }
    fn response(&mut self, id: u64) -> bool {
        if self.pending.as_ref().is_some_and(|(key, _)| *key == id) {
            self.active = self.pending.take().map(|(_, p)| p);
            return true;
        }
        false
    }
}

#[derive(Default)]
struct Reports {
    serial: u64,
    committed: bool,
    dirty: bool,
    blocked: u32,
    counts: BTreeMap<(String, Kind), u32>,
    changed: VecDeque<(String, Kind)>,
    last: Option<Instant>,
}
impl Reports {
    fn reset(&mut self) {
        *self = Self {
            serial: self.serial.wrapping_add(1),
            last: self.last,
            ..Self::default()
        };
    }
    fn address(&mut self) {
        self.committed = true;
        self.dirty = true;
    }
    fn hit(&mut self, serial: u64, url: &str, kind: Kind) {
        if serial != self.serial {
            return;
        }
        self.blocked = self.blocked.saturating_add(1);
        self.dirty = true;
        let Some(host) = Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
        else {
            return;
        };
        let key = (host.trim_end_matches('.').to_owned(), kind);
        if self.counts.len() >= 100 && !self.counts.contains_key(&key) {
            return;
        }
        let count = self.counts.entry(key.clone()).or_default();
        *count = count.saturating_add(1);
        if !self.changed.contains(&key) {
            self.changed.push_back(key);
        }
    }
    fn take(&mut self, now: Instant, enabled: bool) -> Option<WebEvent> {
        if !self.committed
            || !self.dirty
            || self
                .last
                .is_some_and(|t| now.duration_since(t) < Duration::from_millis(250))
        {
            return None;
        }
        self.last = Some(now);
        let recent = self
            .changed
            .drain(..self.changed.len().min(20))
            .map(|key| Hit {
                count: self.counts[&key],
                host: key.0,
                kind: key.1,
            })
            .collect();
        self.dirty = !self.changed.is_empty();
        Some(WebEvent::Filtering {
            enabled,
            blocked: self.blocked,
            recent,
        })
    }
}

#[derive(Default)]
pub(super) struct Filtering {
    pages: Pages<rules::Snapshot>,
    active_request: u64,
    top: String,
    reports: Reports,
    stopped: Option<String>,
    confirmed: Option<String>,
}

impl Filtering {
    pub fn document(&self, main: bool, url: &str) -> Option<(rules::Snapshot, String, u64)> {
        if main {
            let (id, policy) = self.pages.pending.as_ref()?;
            Some((policy.clone(), url.into(), *id))
        } else {
            Some((
                self.pages.active.clone()?,
                self.top.clone(),
                self.active_request,
            ))
        }
    }

    pub fn committed(&self, request: u64, policy: &Arc<mellow_blocking::Policy>) -> bool {
        self.active_request == request
            && self
                .pages
                .active
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(&active.policy, policy))
    }

    pub fn install(&mut self, snapshot: rules::Snapshot) {
        self.pages.next = Some(snapshot);
    }
    pub fn confirm(&mut self, url: &str) -> bool {
        if self.stopped.as_deref() != Some(url) {
            return false;
        }
        self.confirmed = self.stopped.take();
        true
    }
    pub fn address(&mut self) {
        self.reports.address();
    }
    pub fn response(&mut self, request: &Request) {
        if self.pages.response(request.identifier()) {
            self.active_request = request.identifier();
            self.top = CefString::from(&request.url()).to_string();
            self.reports.reset();
            self.stopped = None;
        }
    }
}

fn resource(kind: ResourceType) -> Kind {
    match kind {
        ResourceType::MAIN_FRAME | ResourceType::NAVIGATION_PRELOAD_MAIN_FRAME => Kind::Document,
        ResourceType::SCRIPT
        | ResourceType::WORKER
        | ResourceType::SHARED_WORKER
        | ResourceType::SERVICE_WORKER => Kind::Script,
        ResourceType::SUB_FRAME | ResourceType::NAVIGATION_PRELOAD_SUB_FRAME => Kind::Frame,
        ResourceType::STYLESHEET => Kind::Style,
        ResourceType::IMAGE | ResourceType::FAVICON => Kind::Image,
        ResourceType::FONT_RESOURCE => Kind::Font,
        ResourceType::XHR => Kind::Fetch,
        ResourceType::MEDIA => Kind::Media,
        ResourceType::OBJECT | ResourceType::PLUGIN_RESOURCE => Kind::Object,
        ResourceType::PING | ResourceType::CSP_REPORT => Kind::Ping,
        _ => Kind::Other,
    }
}

impl State {
    pub fn report(&self) {
        let mut f = self.filters.lock().unwrap();
        let enabled = self.filtering()
            && f.pages
                .active
                .as_ref()
                .is_some_and(|p| p.policy.active(&f.top));
        if let Some(event) = f.reports.take(Instant::now(), enabled) {
            self.emit(event);
        }
    }

    pub fn popup(&self, url: &str) -> bool {
        if !self.filtering() {
            return true;
        }
        let mut f = self.filters.lock().unwrap();
        let Some(page) = &f.pages.active else {
            return false;
        };
        let verdict = page.policy.check(&Query {
            url,
            source: &f.top,
            top: &f.top,
            kind: Kind::Popup,
            method: "GET",
        });
        if matches!(verdict, Verdict::Allow) {
            return true;
        }
        let serial = f.reports.serial;
        f.reports.hit(serial, url, Kind::Popup);
        false
    }

    pub fn check(&self, request: &Request, url: &str, source: &str) -> Verdict {
        let kind = resource(request.resource_type());
        let main = kind == Kind::Document;
        if !self.allowed(url, main) {
            return Verdict::Block;
        }
        if self.tools.is_some() || !self.web || !web_url(url) {
            return Verdict::Allow;
        }
        let (snapshot, top, serial, confirmed) = {
            let mut f = self.filters.lock().unwrap();
            let snapshot = if main {
                let id = request.identifier();
                let redirect = f.pages.pending.as_ref().is_some_and(|(old, _)| *old == id);
                f.pages.start(id, redirect)
            } else {
                f.pages.active.clone().or_else(|| f.pages.next.clone())
            };
            let confirmed = main && f.confirmed.take().as_deref() == Some(url);
            (
                snapshot,
                if main { url.to_owned() } else { f.top.clone() },
                f.reports.serial,
                confirmed,
            )
        };
        if !self.filtering() {
            return Verdict::Allow;
        }
        let Some(snapshot) = snapshot else {
            return Verdict::Block;
        };
        let referer = CefString::from(&request.referrer_url()).to_string();
        let source = if web_url(source) {
            source
        } else if web_url(&referer) {
            &referer
        } else {
            &top
        };
        let method = CefString::from(&request.method()).to_string();
        let decision = snapshot.policy.check(&Query {
            url,
            source,
            top: &top,
            kind,
            method: &method,
        });
        match decision {
            Verdict::Stop if confirmed => return Verdict::Allow,
            Verdict::Stop => {
                self.filters.lock().unwrap().stopped = Some(url.into());
                self.emit(WebEvent::Stopped { url: url.into() });
            }
            Verdict::Block | Verdict::Replace { .. } => {
                self.filters.lock().unwrap().reports.hit(serial, url, kind)
            }
            _ => {}
        }
        decision
    }
}

pub(super) type Replacement = Arc<Mutex<Option<(String, Vec<u8>)>>>;
pub(super) fn replacement(
    data: &Replacement,
    request: Option<&Request>,
) -> Option<ResourceHandler> {
    let (mime, body) = data.lock().unwrap().take()?;
    // Only public bytes from the pinned library are served here. Never
    // copy request cookies or credentials into the replacement. CEF does
    // not expose the Fetch credentials mode, so reflect a serialized web
    // origin even for a credentialed request that sent no cookies.
    let origin = request
        .map(|r| CefString::from(&r.header_by_name(Some(&CefString::from("Origin")))).to_string())
        .filter(|s| {
            s == "null"
                || Url::parse(s).is_ok_and(|url| {
                    matches!(url.scheme(), "http" | "https")
                        && url.origin().ascii_serialization() == *s
                })
        });
    Some(Local::new(mime, Arc::new(body), Arc::default(), origin))
}
wrap_resource_handler! {
    struct Local { mime:String, body:Arc<Vec<u8>>, offset:Arc<Mutex<usize>>,origin:Option<String> }
    impl ResourceHandler {
        fn open(&self,_request:Option<&mut Request>,handle:Option<&mut i32>,_cb:Option<&mut Callback>)->i32{
            if let Some(handle)=handle{*handle=1;}
            1
        }
        fn response_headers(&self,response:Option<&mut Response>,length:Option<&mut i64>,_redirect:Option<&mut CefString>){
            if let Some(length)=length{*length=self.body.len() as i64;}
            if let Some(response)=response{
                if self.mime.is_empty(){response.set_error(Errorcode::BLOCKED_BY_CLIENT);return}
                response.set_status(200);
                response.set_mime_type(Some(&CefString::from(self.mime.as_str())));
                response.set_header_by_name(Some(&CefString::from("Access-Control-Allow-Origin")),Some(&CefString::from(self.origin.as_deref().unwrap_or("*"))),1);
                if self.origin.is_some(){
                    response.set_header_by_name(Some(&CefString::from("Access-Control-Allow-Credentials")),Some(&CefString::from("true")),1);
                    response.set_header_by_name(Some(&CefString::from("Vary")),Some(&CefString::from("Origin")),1);
                }
                response.set_header_by_name(Some(&CefString::from("Cache-Control")),Some(&CefString::from("no-store")),1);
            }
        }
        fn read(&self,data:*mut u8,n:i32,read:Option<&mut i32>,_cb:Option<&mut ResourceReadCallback>)->i32{
            let Some(read)=read else{return 0};
            *read=0;
            if data.is_null() || n<=0{return 0}
            let mut offset=self.offset.lock().unwrap();
            let remaining=&self.body[*offset..];
            let size=remaining.len().min(n as usize);
            if size==0{return 0}
            // SAFETY: CEF provides a writable n-byte buffer for this synchronous read.
            unsafe {std::ptr::copy_nonoverlapping(remaining.as_ptr(),data,size);}
            *offset+=size;
            *read=size as i32;
            1
        }
    }
}
