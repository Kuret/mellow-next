//! Only the launcher depends on the adapter. Assertions observe native events
//! and a page-side verdict, never a screenshot or script injection.
use super::{account::Account, *};
use anyhow::{Context, bail};
use mellow_host::{
    Button, Input,
    forms::{Command, Event, Reason, Role, Secret, Target},
};
use mellow_passwords::{connector::Role as Stored, policy::destination};

type Launch = fn(&str) -> Result<Box<dyn Host>>;

fn click(host: &mut dyn Host, x: f64, y: f64) {
    host.send(Input::Motion(x, y));
    for down in [true, false] {
        host.web(WebAction::Click {
            button: Button::Left,
            down,
            count: 1,
            modifiers: 0,
        });
    }
}

fn audit(host: &mut dyn Host, expected: &str) -> Result<()> {
    click(host, 410., 20.);
    wait_title(host, expected)
}

fn wait(host: &dyn Host, mut accept: impl FnMut(Event) -> Result<bool>) -> Result<()> {
    let start = Instant::now();
    loop {
        for event in host.form_events() {
            ensure!(event.valid());
            ensure!(!matches!(
                event,
                Event::Submitted { .. } | Event::Values { .. }
            ));
            if accept(event)? {
                return Ok(());
            }
        }
        ensure!(host.error().is_none());
        ensure!(start.elapsed() < Duration::from_secs(5), "form timeout");
        thread::sleep(Duration::from_millis(8));
    }
}

fn watch(host: &dyn Host, generation: u64, origin: &str, empty: bool) -> Result<Option<Target>> {
    ensure!(host.forms(Command::Watch {
        generation,
        forms: true,
        submits: false
    }));
    let mut target = None;
    wait(host, |event| {
        match event {
            Event::Capabilities(c) => ensure!(c.fill),
            Event::Forms {
                document,
                revision,
                forms,
                overflow,
            } => {
                ensure!(!overflow && document.top_level() && document.origin == origin);
                ensure!(document.generation == generation);
                if empty {
                    ensure!(forms.is_empty());
                    return Ok(true);
                }
                if let Some(form) = forms.iter().find(|f| f.focused.is_some()) {
                    target = Some(Target {
                        document,
                        revision,
                        id: form.id,
                        purpose: form.purpose,
                        fields: form.fields.clone(),
                    });
                    return Ok(true);
                }
            }
            _ => bail!("unexpected form event"),
        }
        Ok(false)
    })?;
    Ok(target)
}

fn prepare(host: &dyn Host, ticket: u64, target: &Target) -> Result<()> {
    ensure!(host.forms(Command::Prepare {
        ticket,
        target: target.clone()
    }));
    wait(host, |event| match event {
        Event::Prepared {
            ticket: id,
            target: ready,
        } => {
            ensure!(ticket == id && ready == *target);
            Ok(true)
        }
        Event::Forms { .. } | Event::Capabilities(_) => Ok(false),
        _ => bail!("prepare refused"),
    })
}

fn choice(
    account: &mut Account,
    target: &Target,
    ticket: u64,
    once: Option<&str>,
) -> Result<Command> {
    let origin = &target.document.origin;
    let item = account.refresh(origin)?;
    let roles = target.roles();
    let stored = roles
        .iter()
        .map(|role| match role {
            Role::Username => Stored::Username,
            Role::CurrentPassword => Stored::Password,
            Role::Code => Stored::Otp,
            _ => unreachable!(),
        })
        .collect::<Vec<_>>();
    let read = account
        .client
        .get(&item, &destination(origin).unwrap(), &stored, once)?;
    ensure!(read.iter().map(|(r, _)| *r).eq(stored));
    let values = roles
        .into_iter()
        .zip(read)
        .map(|(role, (_, secret))| Ok((role, Secret::new(secret.expose().to_vec())?)))
        .collect::<Result<_>>()?;
    Ok(Command::Fill {
        ticket,
        target: target.clone(),
        values,
    })
}

fn exercise(
    launch: Launch,
    case: Case,
    origin: &str,
    roles: &[Role],
    expected: &str,
) -> Result<()> {
    let mut host = launch(&case.url(origin))?;
    wait_title(&*host, "ready")?;
    ensure!(host.form_events().is_empty());
    let mut target = watch(&*host, 1, origin, false)?.context("missing target")?;
    if matches!(case, Case::Selected) {
        ensure!(target.roles() == [Role::Username, Role::CurrentPassword, Role::Code]);
        target.fields.truncate(1);
    }
    ensure!(target.roles() == roles);
    ensure!(!host.forms(Command::Capture {
        ticket: 1,
        target: target.clone()
    }));
    ensure!(!host.forms(Command::Take { ticket: 1 }));
    ensure!(!host.forms(Command::InspectUsername { ticket: 1 }));
    let mut account = Account::open("fixture")?;
    prepare(&*host, 2, &target)?;
    let fill = choice(&mut account, &target, 2, (origin == OTHER).then_some(LOGIN))?;
    ensure!(host.forms(fill));
    wait(&*host, |event| match event {
        Event::Forms { .. } => Ok(false),
        Event::Filled {
            ticket: 2,
            roles: actual,
        } => {
            ensure!(expected != "partial" && actual == roles);
            Ok(true)
        }
        Event::Refused {
            ticket: 2,
            reason: Reason::Partial,
        } if expected == "partial" => Ok(true),
        _ => bail!("unexpected fill result"),
    })?;
    ensure!(!host.forms(Command::Prepare { ticket: 2, target }));
    audit(&mut *host, expected)
}

#[test]
#[ignore = "scripts/test-signin.py cef"]
fn chromium_choice() -> Result<()> {
    exercise(
        chromium,
        Case::Basic,
        LOGIN,
        &[Role::Username, Role::CurrentPassword],
        "pair",
    )
}

#[test]
#[ignore = "scripts/test-signin.py cef"]
fn chromium_fill_once() -> Result<()> {
    exercise(
        chromium,
        Case::Basic,
        OTHER,
        &[Role::Username, Role::CurrentPassword],
        "pair",
    )
}

#[test]
#[ignore = "scripts/test-signin.py cef"]
fn chromium_stops_on_mutation() -> Result<()> {
    exercise(
        chromium,
        Case::Mutation,
        LOGIN,
        &[Role::Username, Role::CurrentPassword],
        "partial",
    )
}
