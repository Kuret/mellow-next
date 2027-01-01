//! Automatic save offers, from real typing to a confirmed Take. Every case
//! without an offer ends with one on the same view, so a watch that never
//! started cannot pass.
use super::*;
use mellow_host::forms::{Capabilities, Purpose};

const ROLES: [Role; 2] = [Role::Username, Role::CurrentPassword];
/// Longer than the scanner's settling time after a form disappears.
const SILENCE: Duration = Duration::from_secs(3);

/// Private events, after checking that the ordinary ones carry no value.
fn events(host: &dyn Host) -> Result<Vec<Event>> {
    for event in host.events() {
        let ordinary = serde_json::to_string(&event)?;
        ensure!(
            !ordinary.contains("fixture-user") && !ordinary.contains("fixture-password"),
            "private value in ordinary event"
        );
        ensure!(!matches!(event, WebEvent::Failure { .. }));
    }
    ensure!(host.error().is_none(), "engine stopped");
    let events = host.form_events();
    ensure!(events.iter().all(Event::valid));
    Ok(events)
}

fn until<T>(host: &dyn Host, mut accept: impl FnMut(Event) -> Result<Option<T>>) -> Result<T> {
    let start = Instant::now();
    loop {
        let mut found = None;
        for event in events(host)? {
            if matches!(event, Event::Field(_)) {
                continue;
            }
            let next = accept(event)?;
            ensure!(found.is_none() || next.is_none(), "repeated answer");
            found = found.or(next);
        }
        if let Some(found) = found {
            return Ok(found);
        }
        ensure!(start.elapsed() < Duration::from_secs(10), "offer timeout");
        thread::sleep(Duration::from_millis(8));
    }
}

fn silent(host: &dyn Host) -> Result<()> {
    let start = Instant::now();
    while start.elapsed() < SILENCE {
        for event in events(host)? {
            ensure!(
                !matches!(event, Event::Submitted { .. }),
                "unexpected offer"
            );
            ensure!(!matches!(event, Event::Values { .. }), "unsolicited values");
        }
        thread::sleep(Duration::from_millis(8));
    }
    Ok(())
}

fn observe(host: &dyn Host, generation: u64, forms: bool, submits: bool) -> Result<Capabilities> {
    ensure!(host.forms(Command::Watch {
        generation,
        forms,
        submits
    }));
    let found = until(host, |event| match event {
        Event::Capabilities(c) => Ok(Some(c)),
        Event::Forms { .. } => Ok(None),
        _ => bail!("unexpected event before typing"),
    })?;
    ensure!(found.submits == submits, "submit capability");
    // No event says when the listeners are in place.
    thread::sleep(Duration::from_millis(1500));
    Ok(found)
}

fn open(case: Case) -> Result<Box<dyn Host>> {
    let host = launch(&case.url(LOGIN))?;
    wait_title(&*host, "ready")?;
    ensure!(host.form_events().is_empty());
    Ok(host)
}

fn type_login(host: &mut dyn Host) {
    for (y, text) in [(20., "fixture-user"), (64., "fixture-password")] {
        click(host, 30., y);
        host.web(WebAction::Text(text.into()));
    }
}

fn enter(host: &dyn Host) {
    for down in [true, false] {
        host.web(WebAction::Key {
            code: 13,
            modifiers: 0,
            text: if down { "\r".into() } else { String::new() },
            down,
        });
    }
}

fn sign_in(host: &mut dyn Host) -> Result<()> {
    type_login(host);
    click(host, 30., 110.);
    wait_title(host, "gone")
}

/// Bring the empty form back in the same document.
fn restore(host: &mut dyn Host) -> Result<()> {
    click(host, 410., 20.);
    wait_title(host, "ready")
}

fn offer(host: &dyn Host, generation: u64, origin: &str) -> Result<u64> {
    until(host, |event| match event {
        Event::Submitted { ticket, source } => {
            ensure!(source.document.top_level() && source.document.origin == origin);
            ensure!(source.document.generation == generation);
            ensure!(source.purpose == Purpose::SignIn && source.roles() == ROLES);
            Ok(Some(ticket))
        }
        Event::Values { .. } => bail!("values before consent"),
        Event::Refused { .. } => bail!("offer refused"),
        _ => Ok(None),
    })
}

/// The owner's consent. One Take gives this login once.
fn take(host: &dyn Host, ticket: u64) -> Result<()> {
    ensure!(!host.forms(Command::Take { ticket: ticket + 1 }));
    ensure!(host.forms(Command::Take { ticket }));
    ensure!(!host.forms(Command::Take { ticket }));
    until(host, |event| match event {
        Event::Values {
            ticket: actual,
            values,
        } => {
            ensure!(actual == ticket);
            ensure!(values.iter().map(|(role, _)| *role).eq(ROLES));
            let same = values[0].1.expose() == b"fixture-user"
                && values[1].1.expose() == b"fixture-password";
            ensure!(same, "a different login");
            Ok(Some(()))
        }
        Event::Submitted { .. } => bail!("second offer"),
        Event::Refused { .. } => bail!("confirmed login refused"),
        _ => Ok(None),
    })?;
    ensure!(!host.forms(Command::Take { ticket }));
    silent(host)
}

/// The same view still offers and releases a typed login.
fn still_offers(host: &mut dyn Host, generation: u64, origin: &str) -> Result<u64> {
    sign_in(host)?;
    let ticket = offer(host, generation, origin)?;
    take(host, ticket)?;
    Ok(ticket)
}

pub fn save_offer_releases_one_typed_login_after_consent() -> Result<()> {
    let mut host = open(Case::Save)?;
    ensure!(!host.forms(Command::Take { ticket: 1 }));
    observe(&*host, 1, false, true)?;
    ensure!(!host.forms(Command::Take { ticket: 1 }));
    sign_in(&mut *host)?;
    let first = offer(&*host, 1, LOGIN)?;
    // Without an answer, the login stays in the page.
    silent(&*host)?;
    take(&*host, first)?;
    // The keyboard is an equally real submission, and gets a new ticket.
    restore(&mut *host)?;
    type_login(&mut *host);
    enter(&*host);
    wait_title(&*host, "gone")?;
    let second = offer(&*host, 1, LOGIN)?;
    ensure!(second > first && !host.forms(Command::Take { ticket: first }));
    take(&*host, second)
}

pub fn save_offer_survives_an_address_change() -> Result<()> {
    let mut host = open(Case::SaveSpa)?;
    observe(&*host, 1, false, true)?;
    still_offers(&mut *host, 1, LOGIN)?;
    Ok(())
}

pub fn save_offer_works_in_a_shadow_root() -> Result<()> {
    let mut host = open(Case::SaveShadow)?;
    observe(&*host, 1, false, true)?;
    still_offers(&mut *host, 1, LOGIN)?;
    Ok(())
}

pub fn save_offer_survives_a_later_address_change() -> Result<()> {
    let mut host = open(Case::SaveMoved)?;
    observe(&*host, 1, false, true)?;
    sign_in(&mut *host)?;
    let ticket = offer(&*host, 1, LOGIN)?;
    click(&mut *host, 410., 20.);
    wait_title(&*host, "moved")?;
    // Let the browser process finish reporting the new address.
    silent(&*host)?;
    take(&*host, ticket)
}

pub fn save_offer_waits_until_the_form_disappears() -> Result<()> {
    let mut host = open(Case::SaveRejected)?;
    observe(&*host, 1, false, true)?;
    type_login(&mut *host);
    click(&mut *host, 30., 110.);
    wait_title(&*host, "kept")?;
    silent(&*host)?;
    click(&mut *host, 30., 110.);
    wait_title(&*host, "gone")?;
    let ticket = offer(&*host, 1, LOGIN)?;
    take(&*host, ticket)
}

pub fn save_offer_stays_off_by_default() -> Result<()> {
    let mut host = open(Case::Save)?;
    sign_in(&mut *host)?;
    silent(&*host)?;
    restore(&mut *host)?;
    observe(&*host, 1, true, false)?;
    sign_in(&mut *host)?;
    silent(&*host)?;
    restore(&mut *host)?;
    observe(&*host, 2, false, true)?;
    still_offers(&mut *host, 2, LOGIN)?;
    // Turning it off again also forgets a waiting question.
    restore(&mut *host)?;
    sign_in(&mut *host)?;
    let ticket = offer(&*host, 2, LOGIN)?;
    ensure!(host.forms(Command::Watch {
        generation: 3,
        forms: false,
        submits: false
    }));
    ensure!(!host.forms(Command::Take { ticket }));
    silent(&*host)
}

pub fn save_offer_ignores_a_scripted_sign_in() -> Result<()> {
    let mut host = open(Case::SaveScripted)?;
    observe(&*host, 1, false, true)?;
    // This click is real, but it is not on the form.
    click(&mut *host, 410., 20.);
    wait_title(&*host, "gone")?;
    silent(&*host)?;
    restore(&mut *host)?;
    still_offers(&mut *host, 1, LOGIN)?;
    Ok(())
}

pub fn save_offer_ignores_a_login_we_filled() -> Result<()> {
    let mut host = open(Case::Save)?;
    ensure!(host.forms(Command::Watch {
        generation: 1,
        forms: true,
        submits: true
    }));
    let mut submits = false;
    let target = until(&*host, |event| match event {
        Event::Capabilities(c) => {
            submits = c.submits;
            Ok(None)
        }
        Event::Forms {
            document,
            revision,
            forms,
            ..
        } => Ok(forms
            .into_iter()
            .find(|f| f.focused.is_some())
            .map(|form| Target {
                document,
                revision,
                id: form.id,
                purpose: form.purpose,
                fields: form.fields,
            })),
        _ => bail!("unexpected event before filling"),
    })?;
    ensure!(submits && target.roles() == ROLES);
    prepare(&*host, 1, &target)?;
    let values = ROLES
        .into_iter()
        .zip(["fixture-user", "fixture-password"])
        .map(|(role, text)| Ok((role, Secret::new(text.into())?)))
        .collect::<Result<_>>()?;
    ensure!(host.forms(Command::Fill {
        ticket: 1,
        target,
        values
    }));
    filled(&*host, 1, &ROLES)?;
    click(&mut *host, 30., 110.);
    wait_title(&*host, "gone")?;
    silent(&*host)?;
    restore(&mut *host)?;
    still_offers(&mut *host, 1, LOGIN)?;
    Ok(())
}

pub fn save_offer_ends_when_dropped() -> Result<()> {
    let mut host = open(Case::Save)?;
    observe(&*host, 1, false, true)?;
    sign_in(&mut *host)?;
    let ticket = offer(&*host, 1, LOGIN)?;
    ensure!(host.forms(Command::Drop { ticket }));
    ensure!(!host.forms(Command::Take { ticket }));
    silent(&*host)?;
    restore(&mut *host)?;
    let next = still_offers(&mut *host, 1, LOGIN)?;
    ensure!(next > ticket);
    Ok(())
}

pub fn save_offer_ends_with_focus_or_a_lock() -> Result<()> {
    let mut host = open(Case::Save)?;
    for generation in 1..=2 {
        observe(&*host, generation, false, true)?;
        sign_in(&mut *host)?;
        let ticket = offer(&*host, generation, LOGIN)?;
        if generation == 1 {
            host.web(WebAction::Focus(false));
            ensure!(!host.forms(Command::Take { ticket }));
            host.web(WebAction::Focus(true));
        } else {
            host.freeze(true);
            ensure!(!host.forms(Command::Take { ticket }));
            host.freeze(false);
        }
        ensure!(!host.forms(Command::Take { ticket }));
        silent(&*host)?;
        restore(&mut *host)?;
    }
    observe(&*host, 3, false, true)?;
    still_offers(&mut *host, 3, LOGIN)?;
    Ok(())
}

pub fn save_offer_ends_with_its_document() -> Result<()> {
    let mut host = open(Case::SaveLeave)?;
    observe(&*host, 1, false, true)?;
    type_login(&mut *host);
    click(&mut *host, 30., 110.);
    // The sign-in itself leads to another site.
    wait_title(&*host, "ready")?;
    silent(&*host)?;
    observe(&*host, 2, false, true)?;
    sign_in(&mut *host)?;
    let ticket = offer(&*host, 2, OTHER)?;
    host.web(WebAction::Load(Case::Save.url(LOGIN)));
    ensure!(!host.forms(Command::Take { ticket }));
    wait_title(&*host, "ready")?;
    ensure!(!host.forms(Command::Take { ticket }));
    silent(&*host)?;
    observe(&*host, 3, false, true)?;
    still_offers(&mut *host, 3, LOGIN)?;
    Ok(())
}

pub fn save_offer_belongs_to_one_pane() -> Result<()> {
    isolated()?;
    let url = Case::Save.url(LOGIN);
    let mut profile = mellow_host::SiteData::default();
    let mut left = profile.compare(engine(), url.clone(), Size::new(720, 460))?;
    let mut right = profile.compare(engine(), url, Size::new(720, 460))?;
    right.web(WebAction::Focus(true));
    wait_title(&*left, "ready")?;
    wait_title(&*right, "ready")?;
    observe(&*right, 2, false, true)?;
    left.web(WebAction::Focus(true));
    observe(&*left, 1, false, true)?;
    sign_in(&mut *left)?;
    let ticket = offer(&*left, 1, LOGIN)?;
    ensure!(!right.forms(Command::Take { ticket }));
    silent(&*right)?;
    take(&*left, ticket)?;
    ensure!(!right.forms(Command::Take { ticket }));
    silent(&*right)?;
    // Losing the focus may end a watch, so the other pane starts a new one.
    left.web(WebAction::Focus(false));
    right.web(WebAction::Focus(true));
    observe(&*right, 3, false, true)?;
    still_offers(&mut *right, 3, LOGIN)?;
    Ok(())
}
