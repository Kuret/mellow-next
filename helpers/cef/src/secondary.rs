//! Chrome may create an additional browser via a native shortcut without a
//! popup callback. Refuse navigation and close these clientless windows.
//! The page and its native tools always supply their own explicit client.
use cef::*;

wrap_life_span_handler! {
    struct Dismiss;
    impl LifeSpanHandler {
        fn on_after_created(&self, browser:Option<&mut Browser>) {
            if let Some(host)=browser.and_then(|b|b.host()) {
                host.close_browser(1);
            }
        }
    }
}

wrap_request_handler! {
    struct Block;
    impl RequestHandler {
        fn on_before_browse(&self, _browser:Option<&mut Browser>,_frame:Option<&mut Frame>,
            _request:Option<&mut Request>, _gesture:i32, _redirect:i32)->i32 {1}
    }
}

wrap_client! {
    struct Unexpected;
    impl Client {
        fn life_span_handler(&self)->Option<LifeSpanHandler>{Some(Dismiss::new())}
        fn request_handler(&self)->Option<RequestHandler>{Some(Block::new())}
    }
}

wrap_browser_process_handler! {
    pub(super) struct SinglePage;
    impl BrowserProcessHandler {
        fn default_client(&self)->Option<Client>{Some(Unexpected::new())}
    }
}
