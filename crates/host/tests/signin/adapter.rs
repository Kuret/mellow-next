//! Only the launcher depends on the adapter. Assertions observe native events
//! and a page-side verdict, never a screenshot or script injection.
use super::{account::Account, *};
use anyhow::{Context, bail};
use mellow_host::{
    Button, Input,
    forms::{Command, Event, Reason, Role, Secret, Target},
};
use mellow_passwords::{connector::Role as Stored, policy::destination};

mod save;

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
    host.web(WebAction::Focus(true));
    click(host, 410., 20.);
    wait_title(host, expected)
}

fn wait(host: &dyn Host, mut accept: impl FnMut(Event) -> Result<bool>) -> Result<()> {
    let start = Instant::now();
    loop {
        let mut found = false;
        for event in host.form_events() {
            ensure!(event.valid());
            ensure!(!matches!(
                event,
                Event::Submitted { .. } | Event::Values { .. }
            ));
            // A field position may follow any report. It never has a value.
            if !matches!(event, Event::Field(_)) {
                found |= accept(event)?;
            }
        }
        if found {
            return Ok(());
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
            Event::Capabilities(c) if empty && !c.fill => return Ok(true),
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
    if matches!(case, Case::Selection) {
        host.web(WebAction::Accessibility(74));
        let start = Instant::now();
        while !host.events().iter().any(|e| {
            matches!(e, WebEvent::Accessibility(doc)
            if doc.generation == 74 && !doc.nodes.is_empty())
        }) {
            ensure!(start.elapsed() < Duration::from_secs(8), "reader timeout");
            thread::sleep(Duration::from_millis(8));
        }
    }
    let mut target = watch(&*host, 1, origin, false)?.context("missing target")?;
    if matches!(case, Case::Selected) {
        ensure!(target.roles() == [Role::Username, Role::CurrentPassword, Role::Code]);
        target.fields.truncate(1);
    }
    ensure!(target.roles() == roles);
    // Only WebKit can save a typed login on request so far.
    if engine() != "WebKit" {
        ensure!(!host.forms(Command::Capture {
            ticket: 1,
            target: target.clone()
        }));
    }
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
    if matches!(case, Case::Selection) {
        wait_title(&*host, "selected")?;
        // Closing the chooser must not allow a later selection to disclose
        // the same value through the ordinary selection event.
        ensure!(host.forms(Command::Watch {
            generation: 1,
            forms: false,
            submits: false,
        }));
        click(&mut *host, 24., 20.);
        host.web(WebAction::Edit(mellow_host::Edit::SelectAll));
    }
    audit(&mut *host, expected)?;
    if matches!(case, Case::Selection) && Path::new("/cef/mellowcef").exists() {
        // The desktop uses this notification for both Ctrl+C and its menu.
        host.web(WebAction::Load(Case::Copy.url(OTHER)));
        wait_title(&*host, "ready")?;
        click(&mut *host, 410., 20.);
        let start = Instant::now();
        loop {
            for event in host.events() {
                if let WebEvent::Selection(text) = event
                    && !text.is_empty()
                {
                    ensure!(text == "Ordinary article");
                    return Ok(());
                }
            }
            ensure!(
                start.elapsed() < Duration::from_secs(5),
                "selection timeout"
            );
            thread::sleep(Duration::from_millis(8));
        }
    }
    Ok(())
}

#[test]
#[ignore = "scripts/test-signin.py cef"]
fn matching_choice() -> Result<()> {
    exercise(
        launch,
        Case::Basic,
        LOGIN,
        &[Role::Username, Role::CurrentPassword],
        "pair",
    )
}

#[test]
#[ignore = "scripts/test-signin.py cef"]
fn fill_once() -> Result<()> {
    exercise(
        launch,
        Case::Basic,
        OTHER,
        &[Role::Username, Role::CurrentPassword],
        "pair",
    )
}

#[test]
#[ignore = "scripts/test-signin.py cef"]
fn stops_on_mutation() -> Result<()> {
    exercise(
        launch,
        Case::Mutation,
        LOGIN,
        &[Role::Username, Role::CurrentPassword],
        "partial",
    )
}

#[test]
#[ignore = "scripts/test-signin.py cef"]
fn only_fills_explicit_roles() -> Result<()> {
    for case in [Case::Delayed, Case::Decoys, Case::Shadow] {
        exercise(
            launch,
            case,
            LOGIN,
            &[Role::Username, Role::CurrentPassword],
            "pair",
        )
        .with_context(|| format!("{case:?}"))?;
    }
    exercise(launch, Case::Selected, LOGIN, &[Role::Username], "user")?;
    exercise(launch, Case::Split, LOGIN, &[Role::Code], "split")
}

macro_rules! unsafe_form {
    ($name:ident, $case:ident) => {
        #[test]
        #[ignore = "scripts/test-signin.py cef"]
        fn $name() -> Result<()> {
            let mut host = launch(&Case::$case.url(LOGIN))?;
            wait_title(&*host, "ready")?;
            watch(&*host, 1, LOGIN, true)?;
            audit(&mut *host, "empty")?;
            for event in host.form_events() {
                match event {
                    Event::Forms { forms, .. } => ensure!(forms.is_empty()),
                    Event::Capabilities(_) => (),
                    _ => bail!("unsafe target"),
                }
            }
            Ok(())
        }
    };
}

unsafe_form!(hidden, Hidden);
unsafe_form!(readonly, Readonly);
unsafe_form!(covered, Covered);
unsafe_form!(mixed, Mixed);
unsafe_form!(foreign_frame, Frame);
unsafe_form!(sandbox, Sandbox);

#[test]
#[ignore = "scripts/test-signin.py cef"]
fn same_url_reload_revokes_prepared_choice() -> Result<()> {
    let mut host = launch(&Case::Basic.url(LOGIN))?;
    wait_title(&*host, "ready")?;
    let target = watch(&*host, 1, LOGIN, false)?.unwrap();
    prepare(&*host, 1, &target)?;
    let fill = choice(&mut Account::open("fixture")?, &target, 1, None)?;
    host.web(WebAction::Reload { fresh: true });
    wait_title(&*host, "ready")?;
    let replacement = watch(&*host, 2, LOGIN, false)?.unwrap();
    ensure!(target.document.top != replacement.document.top);
    ensure!(!host.forms(fill));
    ensure!(!host.forms(Command::Prepare { ticket: 2, target }));
    audit(&mut *host, "empty")
}

#[test]
#[ignore = "scripts/test-signin.py cef"]
fn cancel_focus_loss_and_lock_discard_late_values() -> Result<()> {
    let mut host = launch(&Case::Spoof.url(LOGIN))?;
    wait_title(&*host, "ready")?;
    ensure!(host.form_events().is_empty());
    let mut account = Account::open("fixture")?;
    for ticket in 1..=3 {
        let target = watch(&*host, ticket, LOGIN, false)?.unwrap();
        prepare(&*host, ticket, &target)?;
        let late = choice(&mut account, &target, ticket, None)?;
        match ticket {
            1 => ensure!(host.forms(Command::Drop { ticket })),
            2 => {
                host.web(WebAction::Focus(false));
                host.web(WebAction::Focus(true));
            }
            _ => {
                host.freeze(true);
                account.client.forget()?;
                host.freeze(false);
            }
        }
        ensure!(!host.forms(late));
    }
    audit(&mut *host, "empty")
}

#[test]
#[ignore = "scripts/test-signin.py cef"]
fn approval_return_distinguishes_replaced_fields() -> Result<()> {
    let mut host = launch(&Case::Spoof.url(LOGIN))?;
    wait_title(&*host, "ready")?;
    let first = watch(&*host, 1, LOGIN, false)?.unwrap();
    for generation in [2, 4] {
        ensure!(host.forms(Command::Watch {
            generation,
            forms: false,
            submits: false
        }));
        host.web(WebAction::Focus(false));
        host.web(WebAction::Focus(true));
        if generation == 4 {
            click(&mut *host, 400., 100.);
            wait_title(&*host, "replaced")?;
        }
        let next = watch(&*host, generation + 1, LOGIN, false)?.unwrap();
        ensure!(
            (first.fields == next.fields) == (generation == 2),
            "field identity at watch {generation}"
        );
    }
    Ok(())
}

fn engine() -> &'static str {
    if Path::new("/gecko/firefox").exists() {
        "Gecko"
    } else if Path::new("/webkit/mellow-webkit").exists() {
        "WebKit"
    } else {
        "Chromium"
    }
}

#[test]
#[ignore = "scripts/test-signin.py cef"]
fn linked_pane_cannot_consume_another_choice() -> Result<()> {
    isolated()?;
    let url = Case::Basic.url(LOGIN);
    let mut profile = mellow_host::SiteData::default();
    let mut left = profile.compare(engine(), url.clone(), Size::new(720, 460))?;
    let mut right = profile.compare(engine(), url, Size::new(720, 460))?;
    right.web(WebAction::Focus(true));
    wait_title(&*left, "ready")?;
    wait_title(&*right, "ready")?;
    watch(&*right, 2, LOGIN, false)?;
    left.web(WebAction::Focus(true));
    let target = watch(&*left, 1, LOGIN, false)?.unwrap();
    ensure!(!right.forms(Command::Prepare {
        ticket: 1,
        target: target.clone()
    }));
    prepare(&*left, 1, &target)?;
    let fill = choice(&mut Account::open("fixture")?, &target, 1, None)?;
    ensure!(left.forms(fill));
    wait(&*left, |event| match event {
        Event::Filled { ticket: 1, roles } => Ok(roles == [Role::Username, Role::CurrentPassword]),
        Event::Forms { .. } => Ok(false),
        _ => bail!("unexpected linked fill result"),
    })?;
    audit(&mut *left, "pair")?;
    audit(&mut *right, "empty")
}

#[test]
#[ignore = "scripts/test-signin.py cef"]
fn reopening_requires_a_fresh_choice() -> Result<()> {
    let mut host = launch(&Case::Basic.url(LOGIN))?;
    wait_title(&*host, "ready")?;
    let old = watch(&*host, 1, LOGIN, false)?.unwrap();
    prepare(&*host, 1, &old)?;
    let late = choice(&mut Account::open("fixture")?, &old, 1, None)?;
    ensure!(host.forms(Command::Watch {
        generation: 2,
        forms: false,
        submits: false
    }));
    let current = watch(&*host, 3, LOGIN, false)?.unwrap();
    ensure!(!host.forms(late));
    ensure!(!host.forms(Command::Prepare {
        ticket: 2,
        target: old
    }));
    prepare(&*host, 3, &current)?;
    ensure!(host.forms(Command::Drop { ticket: 3 }));
    audit(&mut *host, "empty")
}

fn filled(host: &dyn Host, expected: u64, roles: &[Role]) -> Result<()> {
    wait(host, |event| match event {
        Event::Filled {
            ticket,
            roles: actual,
        } => {
            ensure!(ticket == expected && actual == roles);
            Ok(true)
        }
        Event::Forms { .. } | Event::Capabilities(_) => Ok(false),
        _ => bail!("unexpected delivery result"),
    })
}

#[test]
#[ignore = "scripts/test-signin.py cef"]
fn a_second_page_requires_a_second_action() -> Result<()> {
    let mut host = launch(&Case::First.url(LOGIN))?;
    wait_title(&*host, "ready")?;
    let mut account = Account::open("fixture")?;
    let first = watch(&*host, 1, LOGIN, false)?.unwrap();
    ensure!(first.roles() == [Role::Username]);
    prepare(&*host, 1, &first)?;
    ensure!(host.forms(choice(&mut account, &first, 1, None)?));
    filled(&*host, 1, &first.roles())?;
    audit(&mut *host, "user")?;
    host.web(WebAction::Load(Case::Second.url(SIBLING)));
    wait_title(&*host, "ready")?;
    ensure!(!host.forms(Command::Prepare {
        ticket: 2,
        target: first
    }));
    audit(&mut *host, "empty")?;
    click(&mut *host, 30., 20.);
    let second = watch(&*host, 2, SIBLING, false)?.unwrap();
    ensure!(second.roles() == [Role::CurrentPassword]);
    prepare(&*host, 3, &second)?;
    ensure!(host.forms(choice(&mut account, &second, 3, None)?));
    filled(&*host, 3, &second.roles())?;
    audit(&mut *host, "password")
}

#[test]
#[ignore = "scripts/test-signin.py"]
fn masked_dutch_code_after_a_login_redirect() -> Result<()> {
    let mut host = launch(&Case::Challenge.url(LOGIN))?;
    wait_title(&*host, "ready")?;
    let mut account = Account::open("fixture")?;
    let login = watch(&*host, 1, LOGIN, false)?.unwrap();
    ensure!(login.roles() == [Role::Username, Role::CurrentPassword]);
    prepare(&*host, 1, &login)?;
    ensure!(host.forms(choice(&mut account, &login, 1, None)?));
    filled(&*host, 1, &login.roles())?;
    click(&mut *host, 90., 110.);
    wait_title(&*host, "Tweestapsverificatie")?;
    let code = watch(&*host, 2, LOGIN, false)?.unwrap();
    ensure!(code.roles() == [Role::Code]);
    prepare(&*host, 2, &code)?;
    ensure!(host.forms(choice(&mut account, &code, 2, None)?));
    filled(&*host, 2, &[Role::Code])?;
    audit(&mut *host, "code")
}

#[test]
#[ignore = "scripts/test-signin.py cef"]
fn a_suggestion_needs_a_confirmed_create() -> Result<()> {
    use mellow_passwords::{connector::Error, policy::generate};
    for (selector, case) in [("write-failure", Case::Signup), ("fixture", Case::Change)] {
        let mut host = launch(&case.url(LOGIN))?;
        wait_title(&*host, "ready")?;
        let mut target = watch(&*host, 1, LOGIN, false)?.unwrap();
        target
            .fields
            .retain(|field| matches!(field.role, Role::NewPassword | Role::Confirmation));
        let roles = target.roles();
        ensure!(roles == [Role::NewPassword, Role::Confirmation]);
        let mut account = Account::open(selector)?;
        let item = account.refresh(LOGIN)?;
        prepare(&*host, 1, &target)?;
        let proposed = generate(Some(20), Some(20)).unwrap();
        let reply = account
            .client
            .save(&item.vault, LOGIN, "new", "fixture-user", &proposed);
        if selector == "write-failure" {
            ensure!(matches!(reply, Err(Error::UnknownOutcome)));
            ensure!(host.forms(Command::Drop { ticket: 1 }));
            audit(&mut *host, "empty")?;
        } else {
            let created = reply?;
            ensure!(created.vault == item.vault && created.item != item.item);
            let values = roles
                .iter()
                .map(|&role| Ok((role, Secret::new(proposed.expose().to_vec())?)))
                .collect::<Result<_>>()?;
            ensure!(host.forms(Command::Fill {
                ticket: 1,
                target,
                values
            }));
            filled(&*host, 1, &roles)?;
            audit(&mut *host, "created")?;
        }
    }
    Ok(())
}

#[test]
#[ignore = "scripts/test-signin.py cef"]
fn selected_input_stays_off_the_ordinary_channel() -> Result<()> {
    exercise(
        launch,
        Case::Selection,
        LOGIN,
        &[Role::Username, Role::CurrentPassword],
        "pair",
    )
}

// Keep these here so that `test-signin.py --case` can run one of them.
macro_rules! save_offers {
    ($($name:ident),* $(,)?) => {$(
        #[test]
        #[ignore = "scripts/test-signin.py cef"]
        fn $name() -> Result<()> {
            save::$name()
        }
    )*};
}

save_offers!(
    save_offer_releases_one_typed_login_after_consent,
    save_offer_survives_an_address_change,
    save_offer_works_in_a_shadow_root,
    save_offer_survives_a_later_address_change,
    save_offer_waits_until_the_form_disappears,
    save_offer_stays_off_by_default,
    save_offer_ignores_a_scripted_sign_in,
    save_offer_ignores_a_login_we_filled,
    save_offer_ends_when_dropped,
    save_offer_ends_with_focus_or_a_lock,
    save_offer_ends_with_its_document,
    save_offer_belongs_to_one_pane,
);

#[test]
#[ignore = "scripts/test-signin.py cef"]
fn button_tracks_password_focus() -> Result<()> {
    let mut host = launch(&Case::Basic.url(LOGIN))?;
    wait_title(&*host, "ready")?;
    ensure!(host.forms(Command::Watch {
        generation: 15,
        forms: true,
        submits: true
    }));
    let mut focused = None;
    for (role, y) in [(Role::Username, 0), (Role::CurrentPassword, 44)] {
        if y != 0 {
            click(&mut *host, 30., 64.);
        }
        let start = Instant::now();
        let mut found = false;
        while !found {
            for event in host.form_events() {
                ensure!(event.valid());
                match event {
                    Event::Capabilities(c) => ensure!(c.fill && c.submits),
                    Event::Forms {
                        document,
                        revision,
                        forms,
                        overflow,
                    } => {
                        ensure!(
                            !overflow
                                && document.top_level()
                                && document.origin == LOGIN
                                && document.generation == 15
                        );
                        focused = forms
                            .iter()
                            .find_map(|f| f.fields.iter().find(|field| Some(field.id) == f.focused))
                            .map(|field| (document, revision, field.id, field.role));
                    }
                    Event::Field(b) => {
                        let (doc, rev, id, current) =
                            focused.as_ref().context("box before focus")?;
                        ensure!((&b.document, b.revision, b.field) == (doc, *rev, *id));
                        if *current == role {
                            ensure!((b.x, b.y, b.width, b.height) == (0, y, 220, 44));
                            ensure!(b.view_width >= 220 && b.view_height >= 88);
                            found = true;
                        }
                    }
                    _ => bail!("unexpected event during observation"),
                }
            }
            ensure!(
                host.error().is_none() && start.elapsed() < Duration::from_secs(8),
                "focus box timeout at {y}"
            );
            thread::sleep(Duration::from_millis(8));
        }
    }
    Ok(())
}

#[test]
#[ignore = "scripts/test-signin.py cef"]
fn header_drag_excludes_form_controls() -> Result<()> {
    let mut host = launch(&Case::Menubar.url(LOGIN))?;
    wait_title(&*host, "ready")?;
    // Input, body, menu item, blank menu space, then a link’s upper padding.
    for (x, y) in [
        (25., 20.),
        (280., 130.),
        (245., 20.),
        (300., 20.),
        (500., 54.),
    ] {
        click(&mut *host, x, y);
        thread::sleep(Duration::from_millis(100));
    }
    let start = Instant::now();
    let mut menu = false;
    let mut padding = false;
    loop {
        for event in host.events() {
            if let WebEvent::WindowGrip { x, y } = event {
                // Chromium can report the same press from multiple contexts.
                let on_menu = x.abs_diff(4167) < 32 && y.abs_diff(435) < 32;
                let on_padding = x.abs_diff(6944) < 32 && y.abs_diff(1174) < 32;
                ensure!(
                    on_menu || on_padding,
                    "interactive or out-of-bounds hit {x} {y}"
                );
                menu |= on_menu;
                padding |= on_padding;
            }
        }
        if menu && padding {
            return Ok(());
        }
        ensure!(start.elapsed() < Duration::from_secs(3), "no header hit");
        thread::sleep(Duration::from_millis(12));
    }
}
