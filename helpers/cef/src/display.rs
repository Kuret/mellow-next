use super::State;
use cef::*;
use mellow_surface::{Pointer, WebEvent, unsafe_text, web_url};
use std::sync::{Arc, Mutex};

#[cfg(target_os = "linux")]
pub(super) type CursorHandle = std::os::raw::c_ulong;
#[cfg(target_os = "windows")]
pub(super) type CursorHandle = sys::HCURSOR;
#[cfg(target_os = "macos")]
pub(super) type CursorHandle = *mut u8;

fn document(browser: &Browser) -> Option<String> {
    let url = CefString::from(&browser.main_frame()?.url()).to_string();
    web_url(&url).then_some(url)
}
fn short(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| !unsafe_text(*c))
        .take(256)
        .collect()
}

// Decode only inside Chromium. The shell receives at most 64×64 raw pixels,
// tagged with the exact main document that advertised this icon.
wrap_download_image_callback! {
    pub(super) struct Favicon {
        state: Arc<State>,
        url: String,
    }
    impl DownloadImageCallback {
        fn on_download_image_finished(
            &self,
            _url: Option<&CefString>,
            _status: i32,
            image: Option<&mut Image>,
        ) {
            let Some(image) = image else { return };
            let (mut width, mut height) = (0, 0);
            let Some(bytes) = image.as_bitmap(
                1.0,
                ColorType::BGRA_8888,
                AlphaType::PREMULTIPLIED,
                Some(&mut width),
                Some(&mut height),
            ) else {
                return;
            };
            if !(1..=64).contains(&width)
                || !(1..=64).contains(&height)
                || bytes.size() != (width * height * 4) as usize
            {
                return;
            }
            let mut bgra = vec![0; bytes.size()];
            if bytes.data(Some(&mut bgra), 0) == bgra.len() {
                self.state.emit(WebEvent::Icon {
                    url: self.url.clone(),
                    width: width as u32,
                    height: height as u32,
                    bgra,
                });
            }
        }
    }
}

// GetNavigationEntries visits the list synchronously on the CEF UI thread.
// Read only the timestamps of other entries. The user can visit a public URL
// and a redirected POST result with the same address in the same tab.
#[derive(Default)]
struct Snapshot {
    list: super::navigation::History,
    title: String,
}

wrap_navigation_entry_visitor! {
    struct History {
        url: String,
        snapshot: Arc<Mutex<Snapshot>>,
    }
    impl NavigationEntryVisitor {
        fn visit(&self, entry: Option<&mut NavigationEntry>, current: i32, index: i32, total: i32) -> i32 {
            if !(0..total).contains(&index) || total > 128 {
                return 0;
            }
            let mut snapshot = self.snapshot.lock().unwrap();
            snapshot.list.stamps.resize(total as usize, 0);
            if let Some(entry) = entry.filter(|e| e.is_valid() != 0) {
                snapshot.list.stamps[index as usize] = entry.completion_time().val;
                if current != 0 && CefString::from(&entry.url()).to_string() == self.url {
                    snapshot.list.current = Some(index as usize);
                    snapshot.list.has_post = entry.has_post_data() != 0;
                    snapshot.title = CefString::from(&entry.title()).to_string();
                }
            }
            1
        }
    }
}

fn snapshot(browser: Option<&Browser>, url: &str) -> Snapshot {
    let Some(host) = browser.and_then(|b| b.host()) else {
        return Snapshot::default();
    };
    let data = Arc::new(Mutex::new(Snapshot::default()));
    let mut history = History::new(url.into(), data.clone());
    host.navigation_entries(Some(&mut history), 0);
    std::mem::take(&mut *data.lock().unwrap())
}

fn report_title(state: &State, url: String, raw: &str) {
    let title = short(raw);
    if !title.is_empty() && title != url {
        state.emit(WebEvent::Title { url, title });
    }
}

pub(super) fn pointer(kind: CursorType) -> Pointer {
    match kind {
        CursorType::HAND => Pointer::Hand,
        CursorType::IBEAM | CursorType::VERTICALTEXT => Pointer::Text,
        CursorType::CROSS => Pointer::Cross,
        CursorType::GRAB => Pointer::Grab,
        CursorType::GRABBING => Pointer::Grabbing,
        CursorType::EASTWESTRESIZE
        | CursorType::COLUMNRESIZE
        | CursorType::EASTRESIZE
        | CursorType::WESTRESIZE => Pointer::Horizontal,
        CursorType::NORTHSOUTHRESIZE
        | CursorType::ROWRESIZE
        | CursorType::NORTHRESIZE
        | CursorType::SOUTHRESIZE => Pointer::Vertical,
        CursorType::NOTALLOWED => Pointer::Forbidden,
        _ => Pointer::Default,
    }
}

wrap_display_handler! {
    pub(super) struct Display {
        state: Arc<State>,
    }
    impl DisplayHandler {
        fn on_fullscreen_mode_change(&self, _browser: Option<&mut Browser>, fullscreen: i32) {
            self.state.dock.cover(fullscreen != 0);
            self.state.emit(WebEvent::Fullscreen(fullscreen != 0));
        }

        fn on_media_access_change(
            &self, _browser: Option<&mut Browser>, video: i32, audio: i32,
        ) {
            self.state.capture_status(video != 0, audio != 0);
        }
        fn on_address_change(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            url: Option<&CefString>,
        ) {
            if frame.is_some_and(|f| f.is_main() == 1)
                && let Some(url) = url
            {
                let url = url.to_string();
                self.state.cancel_capture();
                let entry = snapshot(browser.as_deref(), &url);
                let (share, same_document) = self.state.navigation.lock().unwrap().address(&url, &entry.list);
                self.state.emit(WebEvent::Address { url: url.clone(), share, same_document });
                if !same_document {self.state.filters.lock().unwrap().address();}
                if let (Some(browser), Some(index)) = (browser, entry.list.current) {
                    // CanGoBack() itself can lag until a streamed reply finishes.
                    self.state.emit(WebEvent::Loading {
                        running: browser.is_loading() != 0,
                        back: index > 0,
                        forward: index + 1 < entry.list.stamps.len(),
                    });
                    // A traversal may restore a title without firing TitleWasSet.
                    if share && !same_document && !entry.list.has_post {
                        report_title(&self.state, url, &entry.title);
                    }
                }
            }
        }
        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            if let Some(url) = browser.as_deref().and_then(document)
                && let Some(title) = title
            {
                report_title(&self.state, url, &title.to_string());
            }
        }
        fn on_status_message(&self, _browser: Option<&mut Browser>, value: Option<&CefString>) {
            let url = value
                .map(ToString::to_string)
                .filter(|s| web_url(s))
                .unwrap_or_default();
            self.state.emit(WebEvent::Hover(url));
        }
        fn on_favicon_urlchange(
            &self,
            browser: Option<&mut Browser>,
            urls: Option<&mut CefStringList>,
        ) {
            let (Some(browser), Some(urls)) = (browser, urls) else {
                return;
            };
            let (Some(host), Some(url)) = (browser.host(), document(browser)) else {
                return;
            };
            // Accept an icon advertised by this document only from its own origin.
            let Ok(page) = url::Url::parse(&url) else {
                return;
            };
            // The generated list is borrowed for this callback. Its Clone is
            // read-only, whereas this CEF binding iterates a mutable list.
            let Some(icon) = std::mem::take(urls).into_iter().find(|u| {
                web_url(u) && url::Url::parse(u).is_ok_and(|icon| icon.origin() == page.origin())
            }) else {
                return;
            };
            let mut last = self.state.favicon.lock().unwrap();
            if last.as_ref() == Some(&(url.clone(), icon.clone())) {
                return;
            }
            *last = Some((url.clone(), icon.clone()));
            drop(last);
            host.download_image(
                Some(&CefString::from(icon.as_str())),
                1,
                48,
                0,
                Some(&mut Favicon::new(self.state.clone(), url)),
            );
        }
        fn on_cursor_change(
            &self,
            _browser: Option<&mut Browser>,
            _cursor: CursorHandle,
            kind: CursorType,
            _custom: Option<&CursorInfo>,
        ) -> i32 {
            self.state.emit(WebEvent::Cursor(pointer(kind)));
            1
        }
    }
}

wrap_find_handler! {
    pub(super) struct Find {
        state: Arc<State>,
    }
    impl FindHandler {
        fn on_find_result(
            &self,
            _browser: Option<&mut Browser>,
            _id: i32,
            count: i32,
            _selection: Option<&Rect>,
            index: i32,
            done: i32,
        ) {
            if done != 0 {
                self.state.emit(WebEvent::Matches {
                    index: index.max(0) as u32,
                    total: count.max(0) as u32,
                });
            }
        }
    }
}

wrap_context_menu_handler! {
    pub(super) struct Menus {
        state: Arc<State>,
    }
    impl ContextMenuHandler {
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            if let Some(menu) = model {
                menu.clear();
            }
            let Some(p) = params else { return };
            let link = CefString::from(&p.link_url()).to_string();
            self.state.emit(WebEvent::Context {
                x: p.xcoord(),
                y: p.ycoord(),
                link: if web_url(&link) { link } else { String::new() },
                editable: p.is_editable() != 0,
                selection: !CefString::from(&p.selection_text()).to_string().is_empty(),
            });
        }
    }
}
