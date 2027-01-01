//! Ladybird. Owned by WP9. Its helper is in `MELLOW_LADYBIRD_BROWSER`.
use super::Engine;

pub struct Ladybird;

impl Engine for Ladybird {
    fn name(&self) -> &'static str {
        "ladybird"
    }
}
