//! One entry per engine. Each adapter package completes its own.
use anyhow::{Context, Result, bail};
use mellow_host::{Host, Size, browse, browse_gecko};
use mellow_probe::blocking::{Limits, Lists};
use std::{env, path::PathBuf};

pub fn size() -> Size {
    Size::new(720, 460)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Engine {
    Chromium,
    Gecko,
    WebKit,
    Ladybird,
}

/// The rules for one run, apart from the lists.
#[derive(Clone, Copy, Debug, Default)]
pub struct Setup {
    /// Switch `Role::Switch` off, with its subdomains.
    pub switched_off: bool,
}

/// A page with filtering, and a way to replace the lists while it is open.
pub struct Filtered {
    pub host: Box<dyn Host>,
    /// Returns when the helper has confirmed the new generation.
    pub update: Box<dyn FnMut(&Lists) -> Result<()>>,
    /// Open another page in the same helper.
    pub open: Box<dyn FnMut(String) -> Result<Box<dyn Host>>>,
}

impl Engine {
    fn binary(self) -> Result<PathBuf> {
        let name = match self {
            Self::Chromium => "MELLOW_CEF_OSR",
            Self::Gecko => "MELLOW_GECKO",
            Self::WebKit => "MELLOW_WEBKIT",
            Self::Ladybird => "MELLOW_LADYBIRD_BROWSER",
        };
        Ok(env::var_os(name)
            .with_context(|| format!("Set {name}."))?
            .into())
    }

    /// What this engine can't do, from `crates/probe/src/blocking/limits/`.
    pub fn limits(self) -> Limits {
        Limits::of(match self {
            Self::Chromium => "chromium",
            Self::Gecko => "gecko",
            Self::WebKit => "webkit",
            Self::Ladybird => "ladybird",
        })
        .unwrap()
    }

    /// A page without any filtering, in a helper of its own.
    pub fn plain(self, url: String) -> Result<Box<dyn Host>> {
        let binary = self.binary()?;
        match self {
            Self::Chromium => browse(binary, url, size(), false),
            Self::Gecko => browse_gecko(binary, url, size()),
            #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
            Self::Ladybird => mellow_host::browse_ladybird(&binary, &url, size()),
            _ => bail!("{self:?} is not connected yet."),
        }
    }

    /// A page with these lists. Compile `lists.sources()`, start the helper
    /// with the result and open the page through the start gate.
    pub fn filtered(self, lists: &Lists, setup: Setup, url: String) -> Result<Filtered> {
        let _ = (lists, setup, url);
        bail!(
            "The {self:?} adapter is not connected yet. Fill in {} in engines.rs.",
            "Engine::filtered"
        )
    }
}
