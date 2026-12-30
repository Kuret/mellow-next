use anyhow::{Result, ensure};
use mellow_relay::{DailyBackup, Log};
use std::{
    path::Path,
    time::{Duration, SystemTime},
};

// The option travels with this server invocation. Test, recovery and upgrade
// commands must never inherit a backup destination from the user's shell.
pub(super) fn options(args: &[String]) -> Result<(&[String], Option<&Path>)> {
    if let [command, .., flag, value] = args
        && matches!(command.as_str(), "serve" | "serve-direct" | "service-unit")
        && flag == "--daily-backups"
    {
        let path = Path::new(value);
        ensure!(
            path.is_absolute(),
            "Use an absolute path for daily backups."
        );
        ensure!(
            !value.chars().any(char::is_control),
            "Use a daily backup directory without control characters."
        );
        return Ok((&args[..args.len() - 2], Some(path)));
    }
    Ok((args, None))
}

pub(super) fn watch(log: &Log, db: &Path, root: Option<&Path>) {
    let Some(root) = root.map(Path::to_owned) else {
        return;
    };
    let server = log.server;
    let db = db.to_owned();
    tokio::spawn(async move {
        let mut previous = None;
        loop {
            let database = db.clone();
            let folder = root.clone();
            let result = tokio::task::spawn_blocking(move || {
                Log::daily_backup(&database, server, &folder, SystemTime::now())
            })
            .await;
            let message = match result {
                Ok(Ok(DailyBackup::Saved)) => {
                    eprintln!("Saved a verified daily backup.");
                    None
                }
                Ok(Ok(DailyBackup::Current)) => None,
                Ok(Ok(DailyBackup::NeedsRecoveryCode)) => {
                    Some("Create a recovery code in the browser to start daily backups.".to_owned())
                }
                Ok(Err(err)) => Some(format!(
                    "Daily backup failed. The relay will retry in 15 minutes. {err:#}"
                )),
                Err(_) => Some(
                    "Daily backup did not finish. The relay will retry in 15 minutes.".to_owned(),
                ),
            };
            if let Some(text) = &message
                && message != previous
            {
                eprintln!("{text}");
            }
            previous = message;
            tokio::time::sleep(Duration::from_secs(900)).await;
        }
    });
}
