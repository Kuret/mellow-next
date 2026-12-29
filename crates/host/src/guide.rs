//! The native Ladybird test helper renders a compiled copy of the demo.
//! A port label keeps the comparison associated with the other panes.
//! The process is never sent a URL, page content or a browser profile.
use crate::{
    Host, Size,
    pipe::{Backend, PipeHost},
};
use anyhow::{Context, Result};
use std::{env, num::NonZeroU16, path::PathBuf};

pub fn port(url: &str) -> Option<NonZeroU16> {
    let value = url
        .strip_prefix("http://127.0.0.1:")?
        .strip_suffix("/case/guide")?;
    let port = value.parse::<NonZeroU16>().ok()?;
    (port.to_string() == value && mellow_surface::validate(url).is_ok()).then_some(port)
}

/// Only the dedicated guide build and the fixed guide document use this.
pub fn verifying() -> bool {
    env::var("MELLOW_GUIDE_VERIFY").as_deref() == Ok("1")
}

pub fn helper() -> Option<PathBuf> {
    let path = PathBuf::from(env::var_os("MELLOW_LADYBIRD_GUIDE")?);
    (path.is_absolute() && path.is_file()).then_some(path)
}

pub fn compare(url: String, size: Size) -> Result<Box<dyn Host>> {
    port(&url).context("Choose the built-in trail guide.")?;
    let path = helper().context("Build the Ladybird guide helper first.")?;
    Ok(Box::new(PipeHost::launch(
        path,
        url,
        size,
        Backend::LadybirdGuide,
    )?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_canonical_demo_address_can_label_the_built_in_page() {
        let local = "http://127.0.0.1:4567/case/guide";
        assert_eq!(port(local), NonZeroU16::new(4567));
        for other in ["0", "80", "65536", "04567", "+4567", "1234@other.test:4567"] {
            assert_eq!(port(&local.replace("4567", other)), None);
        }
        for other in [
            "compare",
            "guide?url=other",
            "guide#part",
            "a/../guide",
            "guide/",
        ] {
            assert_eq!(port(&local.replace("guide", other)), None);
        }
        assert_eq!(port(&local.replace("127.0.0.1", "localhost")), None);
        assert_eq!(port(&local.replace("http", "https")), None);
    }
}
