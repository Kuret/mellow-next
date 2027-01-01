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
            Self::Chromium => {
                install_plain_lists()?;
                browse(binary, url, size(), false)
            }
            Self::Gecko => browse_gecko(binary, url, size()),
            #[cfg(all(feature = "windows-ladybird", any(windows, target_os = "linux")))]
            Self::Ladybird => mellow_host::browse_ladybird(&binary, &url, size()),
            _ => bail!("{self:?} is not connected yet."),
        }
    }

    /// A page with these lists. Compile `lists.sources()`, start the helper
    /// with the result and open the page through the start gate.
    pub fn filtered(self, lists: &Lists, setup: Setup, url: String) -> Result<Filtered> {
        if self == Self::Chromium {
            return chromium(lists, setup, url);
        }
        bail!(
            "The {self:?} adapter is not connected yet. Fill in {} in engines.rs.",
            "Engine::filtered"
        )
    }
}

fn chromium(lists: &Lists, setup: Setup, url: String) -> Result<Filtered> {
    use mellow_blocking::{Flavor, Target, compile};
    use mellow_filters::Ready;
    use mellow_host::SiteData;
    use mellow_probe::blocking::{Role, Site};
    use std::{
        cell::RefCell,
        fs,
        rc::Rc,
        time::{Duration, Instant},
    };
    let dir = tempfile::tempdir()?;
    let library = env::var_os(mellow_surface::LIBRARY)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../resources/ublock/library.json")
        });
    let binary = Engine::Chromium.binary()?;
    let space = Rc::new(RefCell::new(SiteData::default()));
    let settings = space.clone();
    let install = move |lists: &Lists| -> Result<u64> {
        let file = compile(
            Target {
                flavor: Flavor::Chromium,
                mobile: false,
            },
            &lists.sources(),
        )?;
        let sha256 = file
            .sha256
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let path = dir.path().join(format!("{sha256}.rules"));
        if !path.exists() {
            fs::write(&path, file.bytes)?;
        }
        settings.borrow_mut().set_compiled_rules(
            Ready {
                generation: 1,
                path,
                sha256,
            },
            library.clone(),
        )
    };
    install(lists)?;
    if setup.switched_off {
        let host = Site::shared().names().host(Role::Switch);
        let mut overlay = mellow_surface::Overlay::default();
        overlay.sites.push(mellow_surface::SiteRule {
            host: host.to_owned(),
            exact: host.parse::<std::net::IpAddr>().is_ok(),
            on: false,
        });
        space.borrow_mut().set_rules(overlay, None);
    }
    let profile = space.clone();
    let open = move |url| {
        profile
            .borrow_mut()
            .chromium(binary.clone(), url, size(), true)
    };
    let host = open(url)?;
    let update = move |lists: &Lists| -> Result<()> {
        let generation = install(lists)?;
        let start = Instant::now();
        while !space
            .borrow()
            .rules_applied(mellow_host::Engine::Chromium, generation)
        {
            anyhow::ensure!(
                start.elapsed() < Duration::from_secs(5),
                "missing RulesApplied({generation})"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    };
    Ok(Filtered {
        host,
        open: Box::new(open),
        update: Box::new(update),
    })
}

fn install_plain_lists() -> Result<()> {
    static STORE: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    if STORE.get().is_none() {
        let dir = tempfile::tempdir()?;
        let shipped = mellow_filters::shipped()?;
        let manager = mellow_filters::Manager::open_on_thread(dir.path(), &shipped.lists)?;
        STORE.get_or_init(|| {
            mellow_host::install_rules(manager, shipped.library);
            dir
        });
    }
    Ok(())
}
