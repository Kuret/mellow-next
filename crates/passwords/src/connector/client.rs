use super::{
    wire::{Reply, Wire},
    *,
};
use std::{
    collections::{HashMap, HashSet},
    io::{Read, Write},
};

#[derive(PartialEq, Eq)]
enum Phase {
    New,
    Ready,
    Connected,
    Closed,
}

pub struct Client {
    wire: Option<Wire>,
    phase: Phase,
    snapshots: HashMap<String, u64>,
}

fn id(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn text(s: &str, limit: usize) -> bool {
    s.len() <= limit
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

fn origin(s: &str) -> bool {
    s.len() <= 512 && crate::policy::destination(s).is_some_and(|d| d.origin == s)
}

fn destination(d: &Destination) -> bool {
    d.origin.len() <= 512 && crate::policy::destination(&d.origin).as_ref() == Some(d)
}

impl Client {
    pub fn new(reader: impl Read + Send + 'static, writer: impl Write + Send + 'static) -> Self {
        Self {
            wire: Some(Wire {
                reader: Box::new(reader),
                writer: Box::new(writer),
                id: 0,
            }),
            phase: Phase::New,
            snapshots: HashMap::new(),
        }
    }

    fn close(&mut self) {
        self.wire = None;
        self.phase = Phase::Closed;
        self.snapshots.clear();
    }

    fn run<T>(
        &mut self,
        phase: Phase,
        call: impl FnOnce(&mut Wire) -> Result<T, Error>,
    ) -> Result<T, Error> {
        if self.phase != phase {
            return Err(Error::Invalid);
        }
        let result = call(self.wire.as_mut().ok_or(Error::Io)?);
        if matches!(
            result,
            Err(Error::Io
                | Error::Protocol
                | Error::Locked
                | Error::Denied
                | Error::Timeout
                | Error::UnknownOutcome)
        ) {
            self.close()
        }
        result
    }

    pub fn hello(&mut self, selector: &str, app_version: &str) -> Result<(), Error> {
        if selector.trim().is_empty()
            || !text(selector, 512)
            || app_version.is_empty()
            || !text(app_version, 128)
        {
            return Err(Error::Invalid);
        }
        #[derive(Serialize)]
        struct Hello<'a> {
            protocol: &'a str,
            selector: &'a str,
            app_version: &'a str,
        }
        self.run(Phase::New, |w| {
            w.send(
                "hello",
                Hello {
                    protocol: PROTOCOL,
                    selector,
                    app_version,
                },
                None,
            )?;
            match w.reply()? {
                Reply::Ready {
                    protocol,
                    helper,
                    sdk,
                } if protocol == PROTOCOL && helper == HELPER_VERSION && sdk == SDK_VERSION => {
                    Ok(())
                }
                _ => Err(Error::Protocol),
            }
        })?;
        self.phase = Phase::Ready;
        Ok(())
    }

    pub fn connect(&mut self) -> Result<(), Error> {
        self.run(Phase::Ready, |w| {
            w.send("connect", serde_json::json!({}), None)?;
            w.ok()
        })?;
        self.phase = Phase::Connected;
        Ok(())
    }

    pub fn dismiss(&mut self) -> Result<(), Error> {
        self.snapshots.clear();
        self.run(Phase::Connected, |w| {
            w.send("dismiss", serde_json::json!({}), None)?;
            w.ok()
        })
    }

    pub fn forget(&mut self) -> Result<(), Error> {
        let result = self.run(Phase::Connected, |w| {
            w.send("forget", serde_json::json!({}), None)?;
            w.ok()
        });
        self.close();
        result
    }

    /// The callback sees only website chunks. Commit the replacement hint
    /// index after the entire invocation succeeds.
    pub fn load(&mut self, mut on_vault: impl FnMut(&Vault, &[Site])) -> Result<Load, Error> {
        self.snapshots.clear();
        let mut snapshots = HashMap::new();
        let load = self.run(Phase::Connected, |w| {
            w.send("load", serde_json::json!({}), None)?;
            let mut vaults = Vec::new();
            let mut continuation = false;
            let mut count = 0;
            loop {
                match w.reply()? {
                    Reply::Vault {
                        vault,
                        snapshot,
                        sites,
                        more,
                    } => {
                        count += sites.len();
                        if count > 100_000
                            || sites.len() > 256
                            || sites.iter().any(|s| !origin(&s.origin))
                            || sites.is_empty() && (more || continuation)
                            || snapshot == 0
                            || !id(&vault.id)
                            || !text(&vault.label, 512)
                        {
                            return Err(Error::Protocol);
                        }
                        if continuation {
                            if vaults.last() != Some(&vault)
                                || snapshots.get(&vault.id) != Some(&snapshot)
                            {
                                return Err(Error::Protocol);
                            }
                        } else {
                            if vaults.len() >= 1024
                                || snapshots.insert(vault.id.clone(), snapshot).is_some()
                            {
                                return Err(Error::Protocol);
                            }
                            vaults.push(vault.clone());
                        }
                        on_vault(&vault, &sites);
                        continuation = more;
                    }
                    Reply::Complete { partial } if !continuation => {
                        return Ok(Load { vaults, partial });
                    }
                    _ => return Err(Error::Protocol),
                }
            }
        })?;
        self.snapshots = snapshots;
        Ok(load)
    }

    fn current(&self, r: &ItemRef) -> bool {
        id(&r.item) && self.snapshots.get(&r.vault) == Some(&r.snapshot)
    }

    fn page(&mut self, op: &str, data: impl Serialize, cursor: u64) -> Result<Page, Error> {
        let page = self.run(Phase::Connected, |w| {
            w.send(op, data, None)?;
            match w.reply()? {
                Reply::Page(page) => Ok(page),
                _ => Err(Error::Protocol),
            }
        })?;
        let mut seen = HashSet::new();
        if page.items.len() > 50
            || page
                .next
                .is_some_and(|n| n == 0 || n == cursor || page.items.is_empty())
            || page.items.iter().any(|i| {
                !self.current(&i.reference)
                    || !seen.insert(&i.reference)
                    || !text(&i.title, 512)
                    || !text(&i.vault_label, 512)
                    || !(1..=32).contains(&i.sites.len())
                    || i.sites.iter().any(|s| !origin(&s.origin))
            })
        {
            self.close();
            return Err(Error::Protocol);
        }
        Ok(page)
    }

    pub fn matches(&mut self, dest: &Destination, cursor: u64) -> Result<Page, Error> {
        if !destination(dest) {
            return Err(Error::Invalid);
        }
        let page = self.page(
            "match",
            serde_json::json!({"destination":dest,"cursor":cursor}),
            cursor,
        )?;
        if page
            .items
            .iter()
            .any(|item| !item.sites.iter().any(|s| crate::policy::matches(s, dest)))
        {
            self.close();
            return Err(Error::Protocol);
        }
        Ok(page)
    }

    pub fn search(&mut self, query: &str, cursor: u64) -> Result<Page, Error> {
        if !text(query, 512) {
            return Err(Error::Invalid);
        }
        self.page(
            "search",
            serde_json::json!({"query":query,"cursor":cursor}),
            cursor,
        )
    }

    pub fn names(&mut self, items: &[ItemRef]) -> Result<Vec<Option<String>>, Error> {
        if !(1..=20).contains(&items.len()) {
            return Err(Error::Invalid);
        }
        if items.iter().any(|r| !self.current(r)) {
            return Err(Error::Stale);
        }
        self.run(Phase::Connected, |w| {
            w.send("names", serde_json::json!({"items":items}), None)?;
            match w.reply()? {
                Reply::Names(v)
                    if v.len() == items.len() && v.iter().flatten().all(|s| text(s, 4096)) =>
                {
                    Ok(v)
                }
                _ => Err(Error::Protocol),
            }
        })
    }

    /// The shell supplies fill_once only for explicit confirmation of both
    /// origins on an eligible top-level page. The helper checks the live item.
    pub fn get(
        &mut self,
        item: &ItemRef,
        dest: &Destination,
        roles: &[Role],
        fill_once: Option<&str>,
    ) -> Result<Vec<(Role, Secret)>, Error> {
        if !self.current(item) {
            return Err(Error::Stale);
        }
        if !destination(dest)
            || !(1..=3).contains(&roles.len())
            || roles
                .iter()
                .enumerate()
                .any(|(i, r)| roles[..i].contains(r))
            || fill_once.is_some_and(|s| !origin(s) || s == dest.origin)
        {
            return Err(Error::Invalid);
        }
        let result = self.run(Phase::Connected, |w| {
            let request = serde_json::json!({
                "item": item,
                "destination": dest,
                "roles": roles,
                "fill_once": fill_once,
            });
            w.send("get", request, None)?;
            let mut values = Vec::new();
            for &role in roles {
                let value = w.value(role).map_err(|e| {
                    if values.is_empty() {
                        e
                    } else {
                        Error::Protocol
                    }
                })?;
                values.push((role, value));
            }
            w.ok().map_err(|_| Error::Protocol)?;
            Ok(values)
        });
        if matches!(result, Err(Error::Stale)) {
            self.snapshots.remove(&item.vault);
        }
        result
    }

    pub fn save(
        &mut self,
        vault: &str,
        origin_str: &str,
        title: &str,
        username: &str,
        password: &Secret,
    ) -> Result<ItemRef, Error> {
        if !origin(origin_str)
            || title.trim().is_empty()
            || !text(title, 512)
            || !text(username, 4096)
        {
            return Err(Error::Invalid);
        }
        if self.snapshots.remove(vault).is_none() {
            return Err(Error::Stale);
        }
        #[derive(Serialize)]
        struct Save<'a> {
            vault: &'a str,
            origin: &'a str,
            title: &'a str,
            username: &'a str,
            role: Role,
            length: usize,
        }
        self.run(Phase::Connected, |w| {
            let save = Save {
                vault,
                origin: origin_str,
                title,
                username,
                role: Role::Password,
                length: password.expose().len(),
            };
            w.send("save", save, Some(password))?;
            match w.reply()? {
                Reply::Saved(r) if r.vault == vault && id(&r.item) && r.snapshot != 0 => Ok(r),
                _ => Err(Error::Protocol),
            }
        })
        .map_err(|e| match e {
            Error::Io | Error::Protocol | Error::Timeout => Error::UnknownOutcome,
            _ => e,
        })
    }
}
