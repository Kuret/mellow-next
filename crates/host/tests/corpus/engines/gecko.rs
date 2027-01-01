//! Gecko. Owned by WP6. Its helper is in `MELLOW_GECKO`.
use super::Engine;

pub struct Gecko;

impl Engine for Gecko {
    fn name(&self) -> &'static str {
        "gecko"
    }
}
