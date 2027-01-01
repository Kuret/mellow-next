//! The files and site switches behind Ladybird's own content blocker. Lists
//! come from a verified file in the shared folder. Everything the owner set
//! stays in this helper's temporary home and never reaches that folder.
use anyhow::{Context, Result, ensure};
use mellow_surface::{RULES_DIR, RulesUpdate};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    env, fs,
    hash::{BuildHasher, Hasher, RandomState},
    io,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

// Ladybird reads these two paths at every reload, and only takes them when it
// starts. They are relative to the home that it shares with this helper.
pub const LISTS: &str = "mellow-lists.txt";
pub const OVERLAY: &str = "mellow-rules.txt";
const SEEDS: usize = 256;
const NOTHING: &[u8] = b"! Nothing is blocked.\n";

/// The browser cannot run with the rules it was given.
#[derive(Debug)]
pub struct Unusable;

impl std::fmt::Display for Unusable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("filter rules")
    }
}

impl std::error::Error for Unusable {}

pub struct Rules {
    update: RulesUpdate,
    /// The lists and owner rules in the two files now, or none at all.
    written: Option<(String, String)>,
    /// Changes with every set of files. A page can't guess it.
    pub mark: String,
}

fn load(hash: &str) -> Result<Vec<u8>> {
    let folder = PathBuf::from(env::var_os(RULES_DIR).context("folder")?);
    ensure!(folder.is_absolute());
    let path = folder.join(format!("{hash}.txt"));
    ensure!(path.symlink_metadata()?.is_file());
    let bytes = fs::read(path)?;
    let digest = Sha256::digest(&bytes);
    ensure!(
        digest
            .iter()
            .flat_map(|b| [b >> 4, b & 15])
            .map(|digit| char::from_digit(digit.into(), 16))
            .eq(hash.chars().map(Some))
    );
    // Ladybird drops everything if one byte isn't UTF-8.
    let text = std::str::from_utf8(&bytes)?;
    ensure!(
        text.lines()
            .any(|line| !line.trim().is_empty() && !line.trim_start().starts_with(['!', '[']))
    );
    Ok(bytes)
}

/// Windows refuses to replace a file while Ladybird is reading it.
fn replace(name: &str, bytes: &[u8]) -> Result<()> {
    let part = format!("{name}.part");
    fs::write(&part, bytes)?;
    let deadline = Instant::now() + Duration::from_secs(2);
    while let Err(error) = fs::rename(&part, name) {
        if !cfg!(windows) || Instant::now() >= deadline {
            return Err(error.into());
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

/// Ladybird matches a page's address against every rule, and `adblock` lets a
/// plain rule for a host match a page there. Only `important` rules, which
/// the malware lists use, may refuse a page.
fn overlay(rules: &str, mark: &str) -> String {
    format!("@@*$document\n{rules}\n##.{mark}\n")
}

impl Rules {
    pub fn new(update: RulesUpdate) -> Result<Self> {
        let mut rules = Self {
            written: None,
            mark: String::new(),
            update,
        };
        ensure!(rules.update.valid(), Unusable);
        // Lists that nobody uses yet must be good as well.
        let lists = load(&rules.update.base).map_err(|_| Unusable)?;
        replace(LISTS, NOTHING).map_err(|_| Unusable)?;
        replace(OVERLAY, NOTHING).map_err(|_| Unusable)?;
        if rules.enabled() {
            rules.write(Some(lists)).map_err(|_| Unusable)?;
        }
        Ok(rules)
    }

    pub fn update(&mut self, update: RulesUpdate) -> Result<()> {
        ensure!(update.valid(), Unusable);
        if update.base != self.update.base {
            load(&update.base).map_err(|_| Unusable)?;
        }
        self.update = update;
        Ok(())
    }

    /// Returns whether Ladybird has to read its files again. It tells only
    /// its pages that the blocker is off, and not their workers, so without
    /// a use for rules there must be none.
    pub fn prepare(&mut self, enabled: bool) -> Result<bool> {
        let wanted = (&self.update.base, &self.update.overlay.rules);
        if !enabled {
            if self.written.take().is_none() {
                return Ok(false);
            }
            replace(LISTS, NOTHING)?;
            replace(OVERLAY, NOTHING)?;
            return Ok(true);
        }
        let lists = match &self.written {
            Some((base, rules)) if (base, rules) == wanted => return Ok(false),
            Some((base, _)) if base == wanted.0 => None,
            _ => Some(load(wanted.0)?),
        };
        self.write(lists)?;
        Ok(true)
    }

    fn write(&mut self, lists: Option<Vec<u8>>) -> Result<()> {
        if let Some(lists) = lists {
            replace(LISTS, &lists)?;
        }
        self.mark = format!("mellow-{:016x}", RandomState::new().build_hasher().finish());
        let rules = self.update.overlay.rules.clone();
        replace(OVERLAY, overlay(&rules, &self.mark).as_bytes())?;
        self.written = Some((self.update.base.clone(), rules));
        Ok(())
    }

    pub fn generation(&self) -> u64 {
        self.update.generation
    }

    /// The most specific switch decides. A Space that made its own choice
    /// takes the place of the global switch only.
    pub fn active(&self, host: &str, space: Option<bool>) -> bool {
        self.update
            .overlay
            .sites
            .iter()
            .filter(|site| {
                site.host == host
                    || !site.exact
                        && host
                            .strip_suffix(site.host.as_str())
                            .is_some_and(|rest| rest.ends_with('.'))
            })
            .max_by_key(|site| (site.host.len(), site.exact))
            .map_or(space.unwrap_or(self.update.overlay.enabled), |site| site.on)
    }

    /// Whether a page could need the blocker at all.
    pub fn enabled(&self) -> bool {
        self.update.overlay.enabled || self.update.overlay.sites.iter().any(|site| site.on)
    }

    /// Ladybird compares whole hosts. These are known before any visit. Its
    /// settings page slows down with thousands of them, so a longer list
    /// leaves the rest to the first visit.
    pub fn seeds(&self) -> BTreeSet<String> {
        let sites = || self.update.overlay.sites.iter().filter(|site| !site.on);
        let wide = sites().filter(|site| !site.exact);
        sites()
            .map(|site| site.host.clone())
            .chain(wide.map(|site| format!("www.{}", site.host)))
            .filter(|host| !self.active(host, None))
            .take(SEEDS)
            .collect()
    }
}

/// The host as Ladybird compares it.
pub fn host(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?;
    Some(host.strip_suffix('.').unwrap_or(host).to_owned())
}

/// From <https://fetch.spec.whatwg.org/#bad-port>, as in the pinned Ladybird.
pub fn bad_port(url: &str) -> bool {
    const PORTS: [u16; 83] = [
        0, 1, 7, 9, 11, 13, 15, 17, 19, 20, 21, 22, 23, 25, 37, 42, 43, 53, 69, 77, 79, 87, 95,
        101, 102, 103, 104, 109, 110, 111, 113, 115, 117, 119, 123, 135, 137, 139, 143, 161, 179,
        389, 427, 465, 512, 513, 514, 515, 526, 530, 531, 532, 540, 548, 554, 556, 563, 587, 601,
        636, 989, 990, 993, 995, 1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566,
        6665, 6666, 6667, 6668, 6669, 6679, 6697, 10080,
    ];
    url::Url::parse(url)
        .ok()
        .and_then(|url| url.port())
        .is_some_and(|port| PORTS.binary_search(&port).is_ok())
}

/// The home goes with its host. Don't wait for that.
pub fn forget() {
    for name in [LISTS, OVERLAY] {
        for path in [name.to_owned(), format!("{name}.part")] {
            match fs::remove_file(path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    debug_assert!(false, "{error}");
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_surface::{Overlay, SiteRule};

    fn rules(enabled: bool, sites: &[(&str, bool, bool)]) -> Rules {
        let sites = sites
            .iter()
            .map(|&(host, exact, on)| SiteRule {
                host: host.into(),
                exact,
                on,
            })
            .collect();
        Rules {
            update: RulesUpdate {
                generation: 1,
                base: "a".repeat(64),
                lists: Vec::new(),
                overlay: Overlay {
                    enabled,
                    sites,
                    ..Default::default()
                },
            },
            written: None,
            mark: String::new(),
        }
    }

    #[test]
    fn the_most_specific_switch_decides() {
        let rules = rules(
            true,
            &[
                ("example.nl", false, false),
                ("shop.example.nl", true, true),
                ("help.example.nl", false, true),
                ("help.example.nl", true, false),
            ],
        );
        for (host, on) in [
            ("example.nl", false),
            ("www.example.nl", false),
            ("shop.example.nl", true),
            ("a.shop.example.nl", false),
            ("help.example.nl", false),
            ("a.help.example.nl", true),
            ("myexample.nl", true),
            ("example.nl.test", true),
        ] {
            assert_eq!(rules.active(host, None), on, "{host}");
        }
        assert_eq!(
            rules.seeds().into_iter().collect::<Vec<_>>(),
            ["example.nl", "help.example.nl", "www.example.nl"]
        );
    }

    #[test]
    fn a_space_replaces_the_global_switch_only() {
        let rules = rules(false, &[("on.nl", false, true), ("off.nl", false, false)]);
        for (host, space, on) in [
            ("a.nl", None, false),
            ("a.nl", Some(true), true),
            ("on.nl", Some(false), true),
            ("off.nl", Some(true), false),
        ] {
            assert_eq!(rules.active(host, space), on, "{host} {space:?}");
        }
        assert!(rules.enabled());
    }

    #[test]
    fn hosts_are_compared_the_way_ladybird_does() {
        assert_eq!(
            host("https://Shop.Example.nl.:8443/a").unwrap(),
            "shop.example.nl"
        );
        assert_eq!(host("http://[::1]:80/").unwrap(), "[::1]");
        assert_eq!(host("about:blank"), None);
    }

    #[test]
    fn owner_rules_cannot_undo_the_lines_around_them() {
        assert_eq!(overlay("||a.nl^", "m"), "@@*$document\n||a.nl^\n##.m\n");
    }
}
