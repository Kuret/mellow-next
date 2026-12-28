use super::State;
use cef::*;
use mellow_surface::{Pointer, WebEvent, unsafe_text, web_url};
use std::sync::Arc;

#[cfg(target_os = "linux")]
type CursorHandle = std::os::raw::c_ulong;
#[cfg(target_os = "windows")]
type CursorHandle = sys::HCURSOR;
#[cfg(target_os = "macos")]
type CursorHandle = *mut u8;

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

// CanGoBack() follows loading-state notifications. A committed page
// (including a streamed response) can be usable long before the next
// notification. Ask only for the current entry and its position.
wrap_navigation_entry_visitor! {
    struct History {
        state: Arc<State>,
        url: String,
        running: bool,
        cached_title: bool,
    }
    impl NavigationEntryVisitor {
        fn visit(&self, entry: Option<&mut NavigationEntry>, current: i32, index: i32, total: i32) -> i32 {
            if current != 0 && (0..total).contains(&index)
                && let Some(entry) = entry
                && entry.is_valid() != 0
                && CefString::from(&entry.url()).to_string() == self.url
            {
                self.state.emit(WebEvent::Loading {
                    running: self.running,
                    back: index > 0,
                    forward: index < total - 1,
                });
                // A history traversal can restore the same title without
                // firing TitleWasSet until the response finishes loading.
                if self.cached_title && entry.has_post_data() == 0 {
                    report_title(&self.state, self.url.clone(), &CefString::from(&entry.title()));
                }
            }
            0
        }
    }
}

fn report_title(state: &State, url: String, raw: &CefString) {
    let title = short(&raw.to_string());
    if !title.is_empty() && title != url {
        state.emit(WebEvent::Title { url, title });
    }
}

wrap_display_handler! {
    pub(super) struct Display {
        state: Arc<State>,
    }
    impl DisplayHandler {
        fn on_fullscreen_mode_change(&self, _browser: Option<&mut Browser>, fullscreen: i32) {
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
                let host = browser.as_deref().and_then(|b| b.host());
                let no_post = host.as_ref()
                    .and_then(|host| host.visible_navigation_entry())
                    .filter(|entry| entry.is_valid() != 0 && CefString::from(&entry.url()).to_string() == url)
                    .map(|entry| entry.has_post_data() == 0);
                let (share, same_document) = self.state.navigation.lock().unwrap().address(&url, no_post);
                self.state.emit(WebEvent::Address { url: url.clone(), share, same_document });
                if let (Some(browser), Some(host)) = (browser, host) {
                    let mut history = History::new(self.state.clone(), url, browser.is_loading() != 0, share && !same_document);
                    host.navigation_entries(Some(&mut history), 1);
                }
            }
        }
        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            if let Some(url) = browser.as_deref().and_then(document)
                && let Some(title) = title
            {
                report_title(&self.state, url, title);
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
            self.state.emit(WebEvent::Cursor(match kind {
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
            }));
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
