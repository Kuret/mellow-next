//! Browser-only 1Password controls. Neither rows nor search text are part of
//! the tab, sync, history, general command palette or page input.
use super::*;
use mellow_model::Id;

mod settings;
pub(super) use settings::{Screen, Setting};

fn label(value: &str) -> String {
    let clean: String = value
        .chars()
        .filter(|c| !mellow_address::unsafe_text(*c))
        .take(256)
        .collect();
    format!("\u{2068}{clean}\u{2069}")
}
