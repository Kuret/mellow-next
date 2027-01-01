//! Chromium. Owned by WP4. Its helper is in `MELLOW_CEF_OSR`.
use super::Engine;

pub struct Chromium;

impl Engine for Chromium {
    fn name(&self) -> &'static str {
        "chromium"
    }
}
