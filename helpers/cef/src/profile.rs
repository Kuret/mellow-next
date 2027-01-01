//! One sandboxed CEF browser process per storage partition. These handles
//! exist on the UI thread only. No cookie data is serialized by Mellow.
use super::*;
use mellow_surface::{ProfileCommand, ViewId};
use std::collections::BTreeMap;

const MAX_VIEWS: usize = 32;

// The CEF settings alone do not identify the directory Chromium opened.
// PK_USER_DATA reads chrome::DIR_USER_DATA from Chromium's PathService.
pub(super) fn check_root(root: &str) -> Result<()> {
    // CefString::default() passes null instead of writable storage.
    let mut actual = CefString::from("");
    ensure!(
        get_path(PathKey::USER_DATA, Some(&mut actual)) != 0
            && same_directory(
                std::path::Path::new(root),
                std::path::Path::new(&actual.to_string())
            ),
        "Chromium opened a different data folder."
    );
    Ok(())
}

fn same_directory(expected: &std::path::Path, actual: &std::path::Path) -> bool {
    expected.is_absolute()
        && actual.is_absolute()
        && matches!((expected.canonicalize(), actual.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

pub(super) fn check_path(root: &str) -> Result<()> {
    let root = std::path::Path::new(root);
    ensure!(
        root.is_absolute() && root.is_dir(),
        "Site data folder is unavailable."
    );
    #[cfg(windows)]
    mellow_surface::check_windows_chromium_root(root)?;
    match root.join("Default").symlink_metadata() {
        Ok(info) => {
            ensure!(
                info.is_dir() && !info.is_symlink(),
                "Invalid Chromium profile folder."
            );
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::fs::MetadataExt;
                const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
                ensure!(
                    info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
                    "Invalid Chromium profile folder."
                );
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

// Mellow owns the (optional) local visit log. Saving a cookie jar should
// not opt the user into a second history or a native password manager.
fn restrict(profile: &RequestContext) -> Result<()> {
    for (name, enabled) in [
        ("history.saving_disabled", true),
        ("credentials_enable_service", false),
        ("credentials_enable_autosignin", false),
        ("autofill.profile_enabled", false),
        ("autofill.credit_card_enabled", false),
    ] {
        set_bool(profile, name, enabled)?;
    }
    Ok(())
}

fn set_bool(preferences: &impl ImplPreferenceManager, name: &str, enabled: bool) -> Result<()> {
    let key = CefString::from(name);
    let value = i32::from(enabled);
    if preferences.can_set_preference(Some(&key)) != 0 {
        let mut pref = value_create().context("Chromium cannot create a preference.")?;
        let mut error = CefString::from("");
        ensure!(pref.set_bool(value) != 0, "Invalid Chromium preference.");
        ensure!(
            preferences.set_preference(Some(&key), Some(&mut pref), Some(&mut error)) != 0,
            "Chromium could not set {name}. {error}"
        );
    }
    ensure!(
        preferences
            .preference(Some(&key))
            .is_some_and(|p| p.get_type() == ValueType::BOOL && p.bool() == value),
        "Chromium could not verify {name}."
    );
    Ok(())
}

// Chromium evaluates this local-state preference per component. Unlike
// --disable-component-update it exempts critical data such as CRLSets.
// Do not override administrator policy or change a persistent profile.
pub(super) fn temporary_settings() -> Result<()> {
    const NAME: &str = "component_updates.component_updates_enabled";
    let preferences =
        preference_manager_get_global().context("Chromium settings are unavailable.")?;
    let key = CefString::from(NAME);
    if preferences.can_set_preference(Some(&key)) != 0 {
        set_bool(&preferences, NAME, false)?;
    }
    Ok(())
}

pub(super) fn context(saved: bool) -> Result<RequestContext> {
    let profile = if saved {
        request_context_get_global_context()
    } else {
        request_context_create_context(Some(&RequestContextSettings::default()), None)
    }
    .context("CEF could not open this profile.")?;
    ensure!(
        CefString::from(&profile.cache_path())
            .to_string()
            .is_empty()
            != saved,
        "Chromium could not use the requested storage."
    );
    if saved {
        restrict(&profile)?;
    }
    Ok(profile)
}

pub(super) fn run(saved: bool, pump: pump::Pump) -> Result<()> {
    let writer = output::Writer::start();
    #[cfg(target_os = "windows")]
    let frames = writer.frames.clone();
    let (post, commands) = pump.channel();
    thread::spawn(move || {
        let mut reader = mellow_surface::forms::Reader::new(io::stdin().lock());
        while let Ok(message) = Incoming::read(&mut reader, ProfileCommand::read) {
            // Receipt processing never waits on the UI message pump.
            #[cfg(target_os = "windows")]
            if let Ordinary(ProfileCommand::Received(through)) = message {
                if !frames.lock().unwrap().acknowledge(through) {
                    break;
                }
                continue;
            }
            let done = matches!(message, Ordinary(ProfileCommand::Shutdown));
            if !post(message) || done {
                break;
            }
        }
    });
    let mut profile = context(saved)?;
    let mut views = BTreeMap::<ViewId, view::View>::new();
    let mut highest = 0;
    let mut gate = rules::Gate::default();
    loop {
        let turn = pump.begin();
        if !pump::run() {
            break;
        }
        views.retain(|id, view| {
            view.tick();
            if view.closed() {
                view.state.output.close();
                writer.closed(*id);
                false
            } else {
                true
            }
        });
        let ordinary = match pump.wait(&commands, turn) {
            Ok(Incoming::Forms(Some(id), command)) => {
                if let Some(view) = views.get_mut(&id) {
                    view.form(command);
                }
                continue;
            }
            Ok(Incoming::Forms(None, _)) => break,
            Ok(Ordinary(command)) => Ok(command),
            Err(error) => Err(error),
        };
        match ordinary {
            Ok(ProfileCommand::DropSpace(space)) => {
                gate.forget(space);
                for view in views.values_mut().filter(|v| v.space == Some(space)) {
                    view.close();
                }
            }
            Ok(ProfileCommand::RulesFor { space, update }) => {
                let snapshot = gate.update_space(space, update);
                for (&id, view) in views.iter_mut().filter(|(_, v)| v.space == Some(space)) {
                    match &snapshot {
                        Ok(policy) => view.state.install(policy.clone()),
                        Err(_) => {
                            writer.refused(id, view.policy_failure_url());
                            view.close();
                        }
                    }
                }
            }
            Ok(ProfileCommand::Rules(update)) => {
                let snapshot = gate.update(update)?;
                for view in views.values().filter(|v| v.space.is_none()) {
                    view.state.install(snapshot.clone());
                }
            }
            Ok(ProfileCommand::Prepare(id)) => {
                gate.ready()?;
                writer.prepared(id)
            }
            Ok(ProfileCommand::Open {
                space,
                id,
                size,
                url,
                shield: _,
                filtering,
                linked,
            }) => {
                if id.get() <= highest {
                    break;
                }
                highest = id.get();
                if views.len() >= MAX_VIEWS {
                    writer.closed(id);
                    continue;
                }
                let output = writer.open(Some(id));
                let Some(policy) = gate.for_view(space) else {
                    writer.refused(id, url);
                    writer.closed(id);
                    continue;
                };
                match view::View::new(
                    size,
                    url,
                    output.clone(),
                    true,
                    filtering.unwrap_or(true),
                    Some(&mut profile),
                    linked,
                    Some(policy),
                ) {
                    Ok(mut view) => {
                        view.space = space;
                        views.insert(id, view);
                    }
                    Err(_) => {
                        output.close();
                        writer.closed(id);
                    }
                }
            }
            Ok(ProfileCommand::Send { id, command }) => {
                if matches!(command, Control::Pulse { .. }) {
                    writer.heartbeat();
                }
                if let Some(view) = views.get_mut(&id) {
                    view.dispatch(command);
                }
            }
            #[cfg(target_os = "windows")]
            Ok(ProfileCommand::Received(_)) => unreachable!("receipt forwarded by frame reader"),
            #[cfg(target_os = "linux")]
            Ok(ProfileCommand::SettleInput(_)) => break, // Only valid for WebKitGTK.
            Ok(ProfileCommand::ColorScheme(value)) => {
                scheme::set(value);
                for view in views.values_mut() {
                    view.recolor();
                }
            }
            Ok(ProfileCommand::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    for view in views.values_mut() {
        view.close();
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    while views.values().any(|v| !v.closed()) && Instant::now() < deadline {
        pump::run();
        thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}
