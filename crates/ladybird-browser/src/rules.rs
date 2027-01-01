//! The files and site switches behind Ladybird's own content blocker. Lists
//! come from a verified file in the shared folder. Everything the owner set
//! stays in this helper's temporary home and never reaches that folder.
use anyhow::{Context, Result, ensure};
use mellow_surface::{MAX_SPACE_KEYS, RULES_DIR, RulesUpdate};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    env, fs,
    hash::{BuildHasher, Hasher, RandomState},
    io,
    num::NonZeroU32,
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

/// Opaque and local to this process. None is a profile of one Space.
pub type Key = Option<NonZeroU32>;

/// A Space with an open page, and the choice it made about blocking.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Space {
    pub key: Key,
    pub choice: Option<bool>,
}

/// What one Space asks for.
struct Policy {
    update: RulesUpdate,
    exact: HashMap<String, bool>,
    wide: HashMap<String, bool>,
}

/// Ladybird has one set of rules and switches for all its pages. Spaces that
/// share a profile share those, and where they differ the stricter one wins.
/// A Space can get more filtering than it asked for, and never less.
pub struct Rules {
    spaces: BTreeMap<Key, Policy>,
    /// The host never uses a number twice. Neither does this helper.
    retired: HashSet<NonZeroU32>,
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

/// Whether a line takes filtering away.
fn relaxes(line: &str) -> bool {
    line.starts_with("@@")
        || ["#@#", "#@?#", "#@$#", "#@$?#", "#@%#"]
            .iter()
            .any(|mark| line.contains(mark))
        || line
            .rsplit_once('$')
            .is_some_and(|(_, options)| options.split(',').any(|option| option == "badfilter"))
}

impl Policy {
    fn new(update: RulesUpdate) -> Self {
        let sites = |exact| {
            let sites = update.overlay.sites.iter().filter(|s| s.exact == exact);
            sites.map(|site| (site.host.clone(), site.on)).collect()
        };
        Self {
            exact: sites(true),
            wide: sites(false),
            update,
        }
    }

    /// The most specific switch decides. A Space's own choice takes the
    /// place of the global switch only.
    fn active(&self, host: &str, choice: Option<bool>) -> bool {
        let mut suffixes = std::iter::successors(Some(host), |host| {
            host.split_once('.').map(|(_, rest)| rest)
        });
        self.exact
            .get(host)
            .or_else(|| suffixes.find_map(|suffix| self.wide.get(suffix)))
            .copied()
            .unwrap_or(choice.unwrap_or(self.update.overlay.enabled))
    }

    /// Whether any page here could need the blocker.
    fn enabled(&self, choice: Option<bool>) -> bool {
        choice.unwrap_or(self.update.overlay.enabled)
            || self.update.overlay.sites.iter().any(|site| site.on)
    }
}

impl Rules {
    pub fn new(key: Key, update: RulesUpdate) -> Result<Self> {
        let mut rules = Self {
            spaces: BTreeMap::new(),
            retired: HashSet::new(),
            written: None,
            mark: String::new(),
        };
        rules.update(key, update)?;
        replace(LISTS, NOTHING).map_err(|_| Unusable)?;
        replace(OVERLAY, NOTHING).map_err(|_| Unusable)?;
        rules.prepare(&BTreeSet::new()).map_err(|_| Unusable)?;
        Ok(rules)
    }

    /// Lists that nobody uses yet must be good as well.
    pub fn update(&mut self, key: Key, update: RulesUpdate) -> Result<()> {
        ensure!(update.valid(), Unusable);
        if let Some(number) = key {
            let full = self.spaces.keys().flatten().count() >= MAX_SPACE_KEYS;
            let known = self.spaces.contains_key(&key);
            ensure!(
                !self.retired.contains(&number) && (known || !full),
                Unusable
            );
        }
        if !self.spaces.values().any(|p| p.update.base == update.base) {
            load(&update.base).map_err(|_| Unusable)?;
        }
        self.spaces.insert(key, Policy::new(update));
        Ok(())
    }

    /// Nothing of this Space loads until it has good rules again.
    pub fn fail(&mut self, key: NonZeroU32) {
        self.spaces.remove(&Some(key));
    }

    pub fn retire(&mut self, key: NonZeroU32) {
        self.fail(key);
        self.retired.insert(key);
    }

    /// Before the first page every known Space counts.
    fn live<'a>(
        &'a self,
        open: &'a BTreeSet<Space>,
    ) -> impl Iterator<Item = (&'a Policy, Option<bool>)> {
        let all = self.spaces.values().filter(|_| open.is_empty());
        open.iter()
            .filter_map(|space| Some((self.spaces.get(&space.key)?, space.choice)))
            .chain(all.map(|policy| (policy, None)))
    }

    /// Every blocking rule of any Space, and the exceptions they all have.
    fn text(&self, open: &BTreeSet<Space>) -> String {
        let spaces = self
            .live(open)
            .filter(|(policy, choice)| policy.enabled(*choice))
            .map(|(policy, _)| policy.update.overlay.rules.as_str())
            .collect::<BTreeSet<_>>();
        if spaces.len() < 2 {
            return spaces.first().copied().unwrap_or_default().to_owned();
        }
        let lines = spaces
            .iter()
            .map(|rules| rules.lines().map(str::trim).collect::<Vec<_>>())
            .collect::<Vec<_>>();
        let sets = lines
            .iter()
            .map(|lines| lines.iter().copied().collect::<HashSet<_>>())
            .collect::<Vec<_>>();
        let mut seen = HashSet::new();
        lines
            .into_iter()
            .flatten()
            .filter(|line| !line.is_empty() && !line.starts_with('!'))
            .filter(|line| !relaxes(line) || sets.iter().all(|set| set.contains(line)))
            .filter(|line| seen.insert(*line))
            .flat_map(|line| [line, "\n"])
            .collect()
    }

    /// Returns whether Ladybird has to read its files again. It tells only
    /// its pages that the blocker is off, and not their workers, so without
    /// a use for rules there must be none.
    pub fn prepare(&mut self, open: &BTreeSet<Space>) -> Result<bool> {
        if !self.enabled(open) {
            if self.written.take().is_none() {
                return Ok(false);
            }
            replace(LISTS, NOTHING)?;
            replace(OVERLAY, NOTHING)?;
            return Ok(true);
        }
        // The same lists go to every Space. One can hear of them first.
        let newest = self.spaces.values().max_by_key(|p| p.update.generation);
        let base = newest.context("rules")?.update.base.clone();
        let rules = self.text(open);
        match &self.written {
            Some((old, text)) if (old, text) == (&base, &rules) => return Ok(false),
            Some((old, _)) if *old == base => {}
            _ => replace(LISTS, &load(&base)?)?,
        }
        self.mark = format!("mellow-{:016x}", RandomState::new().build_hasher().finish());
        replace(OVERLAY, overlay(&rules, &self.mark).as_bytes())?;
        self.written = Some((base, rules));
        Ok(true)
    }

    pub fn generation(&self, key: Key) -> Option<u64> {
        self.spaces.get(&key).map(|policy| policy.update.generation)
    }

    /// Whether any open Space wants filtering on this site.
    pub fn active(&self, host: &str, open: &BTreeSet<Space>) -> bool {
        self.live(open)
            .any(|(policy, choice)| policy.active(host, choice))
    }

    /// Whether a page could need the blocker at all.
    pub fn enabled(&self, open: &BTreeSet<Space>) -> bool {
        self.live(open)
            .any(|(policy, choice)| policy.enabled(choice))
    }

    /// Whether any site could be switched off now.
    pub fn switched(&self, open: &BTreeSet<Space>) -> bool {
        self.live(open).all(|(policy, choice)| {
            !choice.unwrap_or(policy.update.overlay.enabled)
                || policy.update.overlay.sites.iter().any(|site| !site.on)
        })
    }

    /// Ladybird compares whole hosts. These are known before any visit. Its
    /// settings page slows down with thousands of them, so a longer list
    /// leaves the rest to the first visit.
    pub fn seeds(&self, open: &BTreeSet<Space>) -> BTreeSet<String> {
        // What is off for everyone is a switch of each Space that blocks.
        let mut blocking = self
            .live(open)
            .filter(|(policy, choice)| choice.unwrap_or(policy.update.overlay.enabled));
        let Some((policy, _)) = blocking.next() else {
            return BTreeSet::new();
        };
        let sites = || policy.update.overlay.sites.iter().filter(|site| !site.on);
        let wide = sites().filter(|site| !site.exact);
        sites()
            .map(|site| site.host.clone())
            .chain(wide.map(|site| format!("www.{}", site.host)))
            .filter(|host| !self.active(host, open))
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

    fn policy(generation: u64, enabled: bool, sites: &[(&str, bool, bool)], rules: &str) -> Policy {
        let sites = sites
            .iter()
            .map(|&(host, exact, on)| SiteRule {
                host: host.into(),
                exact,
                on,
            })
            .collect();
        Policy::new(RulesUpdate {
            generation,
            base: "a".repeat(64),
            lists: Vec::new(),
            overlay: Overlay {
                enabled,
                sites,
                rules: rules.into(),
                ..Default::default()
            },
        })
    }

    fn rules(policies: Vec<Policy>) -> Rules {
        Rules {
            spaces: (1..).map(NonZeroU32::new).zip(policies).collect(),
            retired: HashSet::new(),
            written: None,
            mark: String::new(),
        }
    }

    fn open(keys: &[u32]) -> BTreeSet<Space> {
        keys.iter()
            .map(|&key| Space {
                key: NonZeroU32::new(key),
                choice: None,
            })
            .collect()
    }

    #[test]
    fn the_most_specific_switch_decides() {
        let rules = rules(vec![policy(
            1,
            true,
            &[
                ("example.nl", false, false),
                ("shop.example.nl", true, true),
                ("help.example.nl", false, true),
                ("help.example.nl", true, false),
            ],
            "",
        )]);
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
            assert_eq!(rules.active(host, &open(&[1])), on, "{host}");
        }
        assert_eq!(
            rules.seeds(&open(&[1])).into_iter().collect::<Vec<_>>(),
            ["example.nl", "help.example.nl", "www.example.nl"]
        );
    }

    #[test]
    fn a_choice_replaces_the_global_switch_only() {
        let policy = policy(
            1,
            false,
            &[("on.nl", false, true), ("off.nl", false, false)],
            "",
        );
        for (host, choice, on) in [
            ("a.nl", None, false),
            ("a.nl", Some(true), true),
            ("on.nl", Some(false), true),
            ("off.nl", Some(true), false),
        ] {
            assert_eq!(policy.active(host, choice), on, "{host} {choice:?}");
        }
        assert!(policy.enabled(None));
    }

    #[test]
    fn a_space_that_wants_filtering_always_gets_it() {
        let site = [("a.nl", false, false)];
        let rules = rules(vec![
            policy(1, true, &[], ""),
            policy(2, false, &[], ""),
            policy(3, true, &site, ""),
        ]);
        // Off alone, and on again as soon as another Space has a page.
        assert!(!rules.enabled(&open(&[2])) && !rules.active("b.nl", &open(&[2])));
        assert!(rules.enabled(&open(&[1, 2])) && rules.active("b.nl", &open(&[1, 2])));
        assert!(!rules.active("a.nl", &open(&[3])) && rules.active("a.nl", &open(&[1, 3])));
        assert!(!rules.active("a.nl", &open(&[2, 3])) && rules.active("b.nl", &open(&[2, 3])));
        assert!(rules.seeds(&open(&[1, 3])).is_empty());
        assert_eq!(rules.seeds(&open(&[2, 3])).len(), 2);
        // Two pages of one Space can differ too, in a comparison.
        let mixed = [Some(false), None].map(|choice| Space {
            key: NonZeroU32::new(1),
            choice,
        });
        assert!(rules.active("b.nl", &mixed.into()));
    }

    #[test]
    fn rules_add_up_and_exceptions_need_everyone() {
        let rules = rules(vec![
            policy(
                1,
                true,
                &[],
                "! Mine\n||a.nl^\n@@||both.nl^\n@@||mine.nl^\nb.nl#@#.x\n",
            ),
            policy(
                2,
                true,
                &[],
                "@@||both.nl^\n##.y\n||c.nl^\n||a.nl^$badfilter\n",
            ),
            policy(3, false, &[], "||off.nl^\n"),
        ]);
        let lines = |keys: &[u32]| {
            let text = rules.text(&open(keys));
            text.lines().map(str::to_owned).collect::<BTreeSet<_>>()
        };
        let both = ["||a.nl^", "||c.nl^", "##.y", "@@||both.nl^"];
        assert_eq!(lines(&[1, 2]), both.map(str::to_owned).into());
        // A Space without blocking has no say in the exceptions of others.
        assert_eq!(lines(&[1, 3]), lines(&[1]));
        assert!(lines(&[1]).contains("@@||mine.nl^"));
    }

    #[test]
    fn a_profile_holds_a_limited_number_of_spaces() {
        let update = |number| policy(number, true, &[], "").update;
        let limit = MAX_SPACE_KEYS as u64;
        // They all have the same lists, so no file is read here.
        let mut rules = rules((1..=limit).map(|n| policy(n, true, &[], "")).collect());
        let key = |number: u64| NonZeroU32::new(number as u32);
        assert!(rules.update(key(limit + 1), update(limit + 1)).is_err());
        assert_eq!(rules.generation(key(limit + 1)), None);
        // A known Space can still change, and so can a profile without keys.
        assert!(rules.update(key(3), update(limit + 2)).is_ok());
        assert!(rules.update(None, update(limit + 3)).is_ok());
        // One that leaves makes room, but not for its own number.
        rules.retire(key(3).unwrap());
        assert!(rules.update(key(3), update(limit + 4)).is_err());
        assert!(rules.update(key(limit + 1), update(limit + 5)).is_ok());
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
