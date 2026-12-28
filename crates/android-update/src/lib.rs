//! A separate library for direct Android distributions. Only the compiled
//! release service is reachable. No profiles, relay or WebView are involved.
use anyhow::{Context, ensure};
use mellow_update::{DISTRIBUTION, Product, Release};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use tokio::sync::watch;

uniffi::setup_scaffolding!();

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum UpdateError {
    #[error("Update verification failed.")]
    Verification,
    #[error("Update cancelled.")]
    Cancelled,
}

#[derive(uniffi::Record)]
pub struct AndroidChannel {
    pub name: String,
    pub installed: i32,
}

#[derive(Debug, Eq, PartialEq, uniffi::Record)]
pub struct AndroidPackage {
    pub build: i32,
    pub bytes: i64,
    pub sha256: String,
}

fn version_code(value: u64) -> Option<i32> {
    (1..=2_100_000_000).contains(&value).then_some(value as i32)
}

impl TryFrom<Release> for AndroidPackage {
    type Error = anyhow::Error;
    fn try_from(release: Release) -> anyhow::Result<Self> {
        ensure!(release.product.id() == "android");
        Ok(Self {
            build: version_code(release.build).context("Invalid Android version code")?,
            bytes: release.bytes.try_into()?,
            sha256: release.sha256,
        })
    }
}

#[uniffi::export]
pub fn android_channel() -> Option<AndroidChannel> {
    let source = DISTRIBUTION?;
    Some(AndroidChannel {
        name: source.channel.to_string(),
        installed: version_code(source.build)?,
    })
}

#[derive(uniffi::Object)]
pub struct AndroidUpdate {
    state: PathBuf,
    percent: AtomicU8,
    cancel: watch::Sender<bool>,
}

impl AndroidUpdate {
    // All blocking work runs on the app's IO dispatcher. A cancellation is
    // permanent for one job, including one sent before that job got a thread.
    fn run<T>(&self, work: impl Future<Output = anyhow::Result<T>>) -> Result<T, UpdateError> {
        let mut stop = self.cancel.subscribe();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| UpdateError::Verification)?;
        runtime.block_on(async move {
            tokio::select! {
                biased;
                _ = stop.wait_for(|cancel| *cancel) => Err(UpdateError::Cancelled),
                result = work => result.map_err(|_| UpdateError::Verification),
            }
        })
    }
}

#[uniffi::export]
impl AndroidUpdate {
    #[uniffi::constructor]
    pub fn new(state_directory: String) -> Result<Arc<Self>, UpdateError> {
        let state = PathBuf::from(state_directory);
        if !state.is_absolute() || android_channel().is_none() {
            return Err(UpdateError::Verification);
        }
        Ok(Arc::new(Self {
            state,
            percent: AtomicU8::new(0),
            cancel: watch::channel(false).0,
        }))
    }

    pub fn cancel(&self) {
        self.cancel.send_replace(true);
    }

    pub fn percent(&self) -> u8 {
        self.percent.load(Ordering::Relaxed)
    }

    pub fn check(&self) -> Result<Option<AndroidPackage>, UpdateError> {
        self.run(async {
            let client = DISTRIBUTION
                .context("Missing release channel")?
                .client(Product::from_id("android")?)?;
            client
                .check(&self.state)
                .await?
                .map(AndroidPackage::try_from)
                .transpose()
        })
    }

    /// The caller owns an empty private staging folder. The returned file
    /// stays private until Android package and signing checks also pass.
    pub fn stage(
        &self,
        approved: AndroidPackage,
        directory: String,
    ) -> Result<String, UpdateError> {
        self.run(async {
            let folder = PathBuf::from(directory);
            ensure!(folder.is_absolute() && folder.is_dir() && folder.read_dir()?.next().is_none());
            let source = DISTRIBUTION.context("Missing release channel")?;
            let release = Release {
                channel: source.channel,
                product: Product::from_id("android")?,
                build: approved.build.try_into()?,
                bytes: approved.bytes.try_into()?,
                sha256: approved.sha256,
            };
            ensure!(release.bytes > 0 && version_code(release.build).is_some());
            let client = source.client(release.product)?;
            let result = client
                .download(&self.state, &release, &folder, |bytes| {
                    let progress = (bytes * 100 / release.bytes).min(99) as u8;
                    self.percent.store(progress, Ordering::Relaxed);
                    !*self.cancel.borrow()
                })
                .await?;
            self.percent.store(100, Ordering::Relaxed);
            result
                .into_os_string()
                .into_string()
                .map_err(|_| anyhow::anyhow!("Invalid path"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_update::Channel;

    #[test]
    fn only_a_mobile_target_with_a_real_version_code() {
        let mut signed = Release {
            channel: Channel::Stable,
            product: Product::from_id("android").unwrap(),
            build: 42,
            bytes: 18201,
            sha256: "ab".repeat(32),
        };
        let expected = AndroidPackage {
            build: 42,
            bytes: 18201,
            sha256: "ab".repeat(32),
        };
        assert_eq!(AndroidPackage::try_from(signed.clone()).unwrap(), expected);
        for code in [0, 2_100_000_001, u64::MAX] {
            signed.build = code;
            assert!(AndroidPackage::try_from(signed.clone()).is_err());
        }
        signed.build = 1;
        signed.product = Product::from_id("windows-x64").unwrap();
        assert!(AndroidPackage::try_from(signed).is_err());
        assert!(AndroidUpdate::new("../files".into()).is_err());
    }

    #[test]
    fn early_cancel_cannot_issue_a_request() {
        let job = AndroidUpdate {
            state: PathBuf::new(),
            percent: AtomicU8::new(0),
            cancel: watch::channel(false).0,
        };
        job.cancel();
        assert!(matches!(
            job.run::<()>(async { panic!("Started after cancellation") }),
            Err(UpdateError::Cancelled)
        ));
        assert_eq!(job.percent(), 0);
    }
}
