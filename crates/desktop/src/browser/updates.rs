//! Manual checks for the channel baked into this build. The worker has no
//! session, page, Space, cookies or relay connection. It can only download.
use super::*;
use mellow_update::{Channel, Client, Product, Release};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use tokio::sync::watch;

#[derive(Clone, Copy)]
struct Distribution {
    channel: Channel,
    build: u64,
    base: &'static str,
    root: &'static str,
}

const CHANNEL: Option<Distribution> = include!(concat!(env!("OUT_DIR"), "/release.rs"));

#[derive(Clone, Debug)]
pub(super) enum Action {
    Check,
    Download(Release),
    Cancel,
    Reveal,
}

enum Phase {
    Idle,
    Current,
    Available(Release),
    Saving(Release),
    Ready(Release, PathBuf),
    Failed(&'static str),
}

struct Work {
    stop: watch::Sender<bool>,
    percent: Arc<AtomicU8>,
    displayed: u8,
}

pub(super) struct Updates {
    state: PathBuf,
    work: Option<Work>,
    phase: Phase,
}

impl Updates {
    pub fn new(state: PathBuf) -> Self {
        Self {
            state,
            work: None,
            phase: Phase::Idle,
        }
    }

    pub fn saving(&self) -> bool {
        matches!(self.phase, Phase::Saving(_))
    }
    pub fn poll(&mut self) -> bool {
        let Some(work) = self.work.as_mut() else {
            return false;
        };
        let now = work.percent.load(Ordering::Relaxed);
        std::mem::replace(&mut work.displayed, now) != now
    }

    pub fn entry(&self) -> Option<Entry> {
        CHANNEL?;
        Product::desktop()?;
        let item = Entry::new("refresh-cw", "Browser updates", Op::Menu(Panel::Updates));
        Some(match &self.phase {
            Phase::Available(_) => item.hint("Available"),
            Phase::Ready(..) => item.hint("Saved"),
            Phase::Saving(_) => item.hint("Saving…"),
            Phase::Idle if self.work.is_some() => item.hint("Checking…"),
            _ => item,
        })
    }

    pub fn items(&self) -> Vec<Entry> {
        use self::Action::*;
        let item = |glyph, label: &str, action| Entry::new(glyph, label, Op::Update(action));
        if let Some(task) = &self.work {
            return if *task.stop.borrow() {
                vec![Entry::new("loader-circle", "Cancelling…", Op::Disabled)]
            } else {
                vec![item("x", "Cancel", Cancel)]
            };
        }
        let mut items = Vec::new();
        if let Phase::Available(release) = &self.phase {
            items.push(item(
                "download",
                &format!("Download build {}", release.build),
                Download(release.clone()),
            ));
        }
        if let Phase::Ready(release, _) = &self.phase {
            items.push(item("folder-open", "Show in folder", Reveal));
            items.push(Entry::new(
                "copy",
                "Copy SHA-256",
                Op::Copy(release.sha256.clone()),
            ));
        }
        items.push(item("refresh-cw", "Check for updates", Check));
        items
    }

    pub fn header(&self) -> (String, String) {
        let Some(distribution) = CHANNEL else {
            return Default::default();
        };
        let title = format!(
            "Mellow Next · {} build {}",
            distribution.channel, distribution.build
        );
        let info = match &self.phase {
            Phase::Idle if self.work.is_some() => "Checking the signed release…".into(),
            Phase::Idle => {
                "Check for a newer build. You’ll see the download size before you decide.".into()
            }
            Phase::Failed(reason) => (*reason).into(),
            Phase::Current => "You’re up to date.".into(),
            Phase::Available(release) => format!(
                "Build {} is available ({:.1} MiB). Mellow Next verifies the package and saves it in Downloads. You choose when to install it.",
                release.build,
                release.bytes as f64 / 1048576.
            ),
            Phase::Saving(release) => {
                let pct = self.work.as_ref().map_or(0, |w| w.displayed);
                if pct >= 100 {
                    "Verifying the download…".into()
                } else {
                    format!("Downloading build {} · {pct}%", release.build)
                }
            }
            Phase::Ready(release, _) => format!(
                "Build {} is verified and saved. Close Mellow Next before opening the new build. Extract it to a new folder to keep your current copy.",
                release.build
            ),
        };
        (title, info)
    }
}

impl Browser {
    pub(super) fn update_release(&mut self, action: Action, at: Pos, cx: &mut Cx) {
        let Some(distribution) = CHANNEL else { return };
        if self.core.is_isolated() || self.preview.is_some() {
            return;
        }
        let Some(product) = Product::desktop() else {
            return;
        };
        if let Some(task) = &self.updates.work {
            if matches!(action, Action::Cancel) {
                let _ = task.stop.send(true);
            }
            self.popup(Panel::Updates, at);
            return;
        }
        let wanted = match action {
            Action::Check => None,
            Action::Download(release) if matches!(&self.updates.phase,Phase::Available(r) if *r==release) => {
                Some(release)
            }
            Action::Reveal => {
                if let Phase::Ready(_, path) = &self.updates.phase {
                    if path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                        cx.reveal_path(path);
                    } else {
                        self.tell("This file is no longer in the folder where it was saved.");
                    }
                }
                return;
            }
            _ => return,
        };
        let (stop, mut cancellation) = watch::channel(false);
        let percent = Arc::new(AtomicU8::new(0));
        self.updates.work = Some(Work {
            stop,
            percent: percent.clone(),
            displayed: 0,
        });
        self.updates.phase = wanted.clone().map_or(Phase::Idle, Phase::Saving);
        let state = self.updates.state.clone();
        let worker = cx.background_executor().clone();
        self.popup(Panel::Updates, at);
        cx.spawn(async move |entity, cx| {
            let phase = worker
                .spawn(async move {
                    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    else {
                        return Phase::Failed("Couldn’t start the update check.");
                    };
                    let quit = cancellation.clone();
                    runtime.block_on(async move {
                        tokio::select! {
                            biased;
                            _=cancellation.changed()=>Phase::Idle,
                            result=distribution.run(product,state,wanted,percent,quit)=>result,
                        }
                    })
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.updates.work = None;
                this.updates.phase = phase;
                if let Some((Panel::Updates, pos)) = this.menu {
                    this.popup(Panel::Updates, pos);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Distribution {
    async fn run(
        self,
        product: Product,
        state: PathBuf,
        wanted: Option<Release>,
        percent: Arc<AtomicU8>,
        quit: watch::Receiver<bool>,
    ) -> Phase {
        const CHECK: &str = "Couldn’t verify a current release. Check your connection and the system clock, then try again.";
        let Ok(client) = Client::https(
            self.root.as_bytes().to_vec(),
            self.channel,
            product,
            self.build,
            self.base,
        ) else {
            return Phase::Failed(CHECK);
        };
        let Some(release) = wanted else {
            return match client.check(&state).await {
                Ok(Some(release)) => {
                    let Some(folder) = mellow_downloads::default_folder() else {
                        return Phase::Failed("Couldn’t find the Downloads folder.");
                    };
                    match release.existing(&folder) {
                        Ok(Some(file)) => Phase::Ready(release, file),
                        Ok(None) => Phase::Available(release),
                        Err(_) => Phase::Failed(
                            "A file in Downloads has the same name but couldn’t be verified. Move that file and check again.",
                        ),
                    }
                }
                Ok(None) => Phase::Current,
                Err(_) => Phase::Failed(CHECK),
            };
        };
        let Some(folder) = mellow_downloads::default_folder() else {
            return Phase::Failed("Couldn’t find the Downloads folder.");
        };
        if !folder.is_dir() && std::fs::create_dir(&folder).is_err() && !folder.is_dir() {
            return Phase::Failed("Couldn’t open the Downloads folder.");
        }
        match client
            .download(&state, &release, &folder, |done| {
                percent.store((done * 100 / release.bytes) as u8, Ordering::Relaxed);
                !*quit.borrow() && !quit.has_changed().unwrap_or(true)
            })
            .await
        {
            Ok(path) => Phase::Ready(release, path),
            Err(_) if *quit.borrow() => Phase::Idle,
            Err(e) if e.downcast_ref::<mellow_downloads::SaveError>().is_some() => {
                Phase::Failed("The system couldn’t verify the download.")
            }
            Err(_) => Phase::Failed(
                "Couldn’t verify or save this update. Check your connection, free space and existing files in Downloads.",
            ),
        }
    }
}
