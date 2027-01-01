use super::*;
use mellow_host::PasswordProcess;
use mellow_passwords::{
    connector::{Client, Error, ItemRef, Role, Secret},
    policy::{destination, manual_origin, matches},
};
use sha2::{Digest, Sha256};

pub(super) struct Account {
    pub client: Client,
    _process: PasswordProcess,
}

impl Account {
    pub fn open(selector: &str) -> Result<Self> {
        isolated()?;
        let binary = Path::new("/fake");
        let digest = Sha256::digest(std::fs::read(binary)?);
        ensure!(format!("{digest:x}") == std::fs::read_to_string("/fake.sha")?);
        let (process, reader, writer) = PasswordProcess::start(binary)?;
        let mut client = Client::new(reader, writer);
        client.hello(selector, "1")?;
        client.connect()?;
        Ok(Self {
            client,
            _process: process,
        })
    }

    pub fn refresh(&mut self, origin: &str) -> Result<ItemRef> {
        let dest = destination(origin).unwrap();
        let mut hint = false;
        let load = self.client.load(|_, sites| {
            hint |= sites.iter().any(|site| matches(site, &dest));
        })?;
        ensure!(!load.partial);
        let mut page = self.client.matches(&dest, 0)?;
        ensure!(hint != page.items.is_empty());
        if origin == OTHER {
            ensure!(!hint);
            page = self.client.search("fixture", 0)?;
        }
        ensure!(page.items.len() == 1 && page.next.is_none());
        let item = page.items.pop().unwrap();
        if origin == OTHER {
            ensure!(manual_origin(&item.sites, &dest).as_deref() == Some(LOGIN));
        } else {
            ensure!(item.sites.iter().any(|site| matches(site, &dest)));
        }
        Ok(item.reference)
    }
}

#[test]
#[ignore = "scripts/test-signin.py cef"]
fn manual_choice_requires_separate_origin_confirmation_each_time() -> Result<()> {
    let mut account = Account::open("fixture")?;
    let item = account.refresh(OTHER)?;
    let dest = destination(OTHER).unwrap();
    let roles = &[Role::Password];
    for confirmation in [None, Some(SIBLING)] {
        ensure!(matches!(
            account.client.get(&item, &dest, roles, confirmation),
            Err(Error::Invalid)
        ));
    }
    let read = account.client.get(&item, &dest, roles, Some(LOGIN))?;
    ensure!(read.len() == 1 && read[0].1.expose() == b"fixture-password");
    ensure!(matches!(
        account.client.get(&item, &dest, roles, None),
        Err(Error::Invalid)
    ));
    account.client.dismiss()?;
    ensure!(matches!(
        account.client.get(&item, &dest, roles, Some(LOGIN)),
        Err(Error::Stale)
    ));
    account.refresh(SIBLING)?;
    Ok(())
}

#[test]
#[ignore = "scripts/test-signin.py cef"]
fn lost_write_reply_never_reports_success_or_retries() -> Result<()> {
    let mut account = Account::open("write-failure")?;
    let item = account.refresh(LOGIN)?;
    let secret = Secret::new(b"fixture-password".to_vec())?;
    ensure!(matches!(
        account
            .client
            .save(&item.vault, LOGIN, "new", "fixture-user", &secret),
        Err(Error::UnknownOutcome)
    ));
    ensure!(account.client.load(|_, _| {}).is_err());
    Ok(())
}
