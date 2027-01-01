//! Blocking, compared between engines. See README.md in this folder.
mod budgets;
mod engines;
mod fixtures;
mod gate;
mod replay;

/// The same tests for every engine. A new engine needs one line here.
macro_rules! engine {
    ($name:ident, $engine:expr, $needs:literal) => {
        mod $name {
            use crate::{budgets, engines, fixtures, gate, replay};
            use anyhow::Result;

            #[test]
            #[ignore = $needs]
            fn without_filtering() -> Result<()> {
                fixtures::without_filtering(&$engine)
            }

            #[test]
            #[ignore = $needs]
            fn with_filtering() -> Result<()> {
                fixtures::with_filtering(&$engine)
            }

            #[test]
            #[ignore = $needs]
            fn late_rules() -> Result<()> {
                gate::late(&$engine)
            }

            #[test]
            #[ignore = $needs]
            fn broken_rules() -> Result<()> {
                gate::broken(&$engine)
            }

            #[test]
            #[ignore = "needs tools/replay.sh as well"]
            fn recorded_pages() -> Result<()> {
                replay::recorded_pages(&$engine)
            }

            #[test]
            #[ignore = "measures time and memory on a quiet machine"]
            fn budget() -> Result<()> {
                budgets::budgets(&$engine)
            }
        }
    };
}

engine!(chromium, engines::Chromium, "needs MELLOW_CEF_OSR");
engine!(gecko, engines::Gecko, "needs MELLOW_GECKO");
#[cfg(target_os = "linux")]
engine!(webkit, engines::WebKit, "needs MELLOW_WEBKIT");
engine!(ladybird, engines::Ladybird, "needs MELLOW_LADYBIRD_BROWSER");
