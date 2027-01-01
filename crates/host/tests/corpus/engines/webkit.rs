//! WebKit. Owned by WP8. Its helper is in `MELLOW_WEBKIT`.
use super::Engine;

pub struct WebKit;

impl Engine for WebKit {
    fn name(&self) -> &'static str {
        "webkit"
    }
}
