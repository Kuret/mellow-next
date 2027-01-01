use super::*;

// Keep only the references and matching policy for the chooser's current
// result set. A reference is never authority across invocations.
#[derive(Default)]
pub(super) struct Panel {
    destination: Option<Destination>,
    offered: HashMap<ItemRef, Option<String>>,
    // Matching rows of the opened page, and whether each may be used on the
    // whole domain. Only these can teach a username.
    matched: HashMap<ItemRef, bool>,
    learned: hints::Learned,
    vaults: Vec<String>,
}

fn refresh(
    c: &mut Client,
    binding: &Binding,
    control: &Control,
    dest: &Destination,
    first_match: Option<&OnceLock<String>>,
) -> Result<Load, Error> {
    let session = binding.current()?;
    let key = session
        .password_hint_key(&binding.space, binding.account)
        .ok()
        .filter(|_| binding.settings.cache != PasswordCache::Off);
    drop(session);
    let mut index = hints::Index::default();
    control.check()?;
    let load = c.load(|vault, sites| {
        if let Some(first) = first_match
            && first.get().is_none()
            && sites.iter().any(|site| policy::matches(site, dest))
        {
            let _ = first.set(vault.label.clone());
        }
        if let Some(key) = &key {
            index.extend(key, sites)
        }
    })?;
    control.check()?;
    let session = binding.current()?;
    // A partial read must not evict still-valid hints. A failure to persist
    // this optional optimization must not discard live matches either.
    if !load.partial && key.is_some() {
        let bytes = if binding.settings.cache == PasswordCache::Usernames {
            let prior = session.password_hints(&binding.space, binding.account);
            index.encode_named(prior.ok().flatten().as_deref())
        } else {
            index.encode()
        };
        control.check()?;
        let _ = session.save_password_hints_if_current(
            &binding.space,
            binding.account,
            &bytes,
            &binding.settings,
        );
    }
    Ok(load)
}
impl Panel {
    fn dest(&self, url: &str) -> Result<&Destination, Error> {
        let dest = self.destination.as_ref().ok_or(Error::Stale)?;
        if policy::destination(url).as_ref() != Some(dest) {
            return Err(Error::Stale);
        }
        Ok(dest)
    }

    fn remember(&mut self, page: &Page, cursor: u64, manual: bool) -> Result<(), Error> {
        let dest = self.destination.as_ref().ok_or(Error::Stale)?;
        if cursor == 0 {
            self.offered.clear();
            self.matched.clear();
        }
        for entry in &page.items {
            let mut wide = None;
            for site in entry.sites.iter().filter(|s| policy::matches(s, dest)) {
                let anywhere = site.behavior == Behavior::Anywhere && dest.domain.is_some();
                wide = Some(wide == Some(true) || anywhere);
            }
            let once = if wide.is_some() {
                None
            } else if manual && let Some(origin) = policy::manual_origin(&entry.sites, dest) {
                Some(origin)
            } else {
                continue;
            };
            if self.offered.len() >= 500 {
                break;
            }
            self.offered.insert(entry.reference.clone(), once);
            if let Some(wide) = wide.filter(|_| !manual) {
                self.matched.insert(entry.reference.clone(), wide);
            }
        }
        Ok(())
    }

    /// Keep the usernames shown for this page, in place of older ones. This
    /// never reads anything itself.
    fn keep(&self, binding: &Binding, control: &Control) {
        if binding.settings.cache != PasswordCache::Usernames {
            return;
        }
        let Some(dest) = &self.destination else {
            return;
        };
        rewrite(binding, control, |prior, key| {
            hints::learn(&prior?, key, dest, &self.learned)
        });
    }

    pub(super) fn run(
        &mut self,
        c: &mut Client,
        binding: &Binding,
        control: &Control,
        request: Request,
        first_match: Option<&OnceLock<String>>,
    ) -> Outcome {
        match request {
            Request::Open { url } => {
                let dest = policy::destination(&url).ok_or(Error::Invalid)?;
                *self = Self::default();
                let load = refresh(c, binding, control, &dest, first_match)?;
                self.vaults = load.vaults.iter().map(|v| v.id.clone()).collect();
                control.check()?;
                let page = c.matches(&dest, 0)?;
                self.destination = Some(dest);
                self.remember(&page, 0, false)?;
                if self.matched.is_empty() {
                    // No login is left here, so no name can be shown again.
                    self.keep(binding, control);
                }
                Ok(Reply::Opened { load, page })
            }
            Request::Matches { url, cursor } => {
                let page = c.matches(self.dest(&url)?, cursor)?;
                self.remember(&page, cursor, false)?;
                Ok(Reply::Page(page))
            }
            Request::Search { query, cursor } => {
                self.destination.as_ref().ok_or(Error::Stale)?;
                let page = c.search(&query, cursor)?;
                self.remember(&page, cursor, true)?;
                Ok(Reply::Page(page))
            }
            Request::Names(items) => {
                if !items.iter().all(|i| self.offered.contains_key(i)) {
                    return Err(Error::Stale);
                }
                let names = c.names(&items)?;
                for (item, name) in items.iter().zip(&names) {
                    if let (Some(&wide), Some(name)) = (self.matched.get(item), name) {
                        self.learned.add(wide, name);
                    }
                }
                self.keep(binding, control);
                Ok(Reply::Names(names))
            }
            Request::Get {
                item,
                url,
                roles,
                fill_once,
            } => {
                let dest = self.dest(&url)?;
                if self.offered.get(&item) != Some(&fill_once) {
                    return Err(Error::Denied);
                }
                Ok(Reply::Values(c.get(
                    &item,
                    dest,
                    &roles,
                    fill_once.as_deref(),
                )?))
            }
            Request::Save {
                vault,
                url,
                title,
                username,
                password,
            } => {
                if !self.vaults.contains(&vault) {
                    return Err(Error::Stale);
                }
                let dest = self.dest(&url)?;
                let item = c.save(&vault, &dest.origin, &title, &username, &password)?;
                drop(password);
                *self = Self::default();
                Ok(Reply::Saved(item))
            }
        }
    }
}
