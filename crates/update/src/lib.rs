//! Check a release against a trusted root supplied with the browser.
//! Update requests carry no browsing or personal relay credentials.
mod cache;
mod catalog;
mod stage;
mod transport;

use cache::Cache;
use catalog::Package;
pub use catalog::{Channel, Product};
use transport::{Https, PACKAGE_LIMIT};

use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;
use tokio::time::timeout;
use tough::{FilesystemTransport, Limits, Repository, RepositoryLoader, TargetName, Transport};
use url::Url;

/// The release service and starting trust root come only from the build.
#[derive(Clone, Copy)]
pub struct Distribution {
    pub channel: Channel,
    pub build: u64,
    base: &'static str,
    root: &'static str,
}

pub const DISTRIBUTION: Option<Distribution> = include!(concat!(env!("OUT_DIR"), "/release.rs"));

impl Distribution {
    pub fn client(self, product: Product) -> Result<Client> {
        Client::https(
            self.root.as_bytes().to_vec(),
            self.channel,
            product,
            self.build,
            self.base,
        )
    }
}

/// The caller supplies an out-of-band root and never obtains trust from
/// the update server, a web page or a sync message.
pub struct Client {
    root: Vec<u8>,
    channel: Channel,
    product: Product,
    installed: u64,
    source: Source,
}

enum Source {
    Network(Url, Https),
    Offline(Url),
}

/// No display strings are supplied by the release server.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Release {
    pub channel: Channel,
    pub product: Product,
    pub build: u64,
    pub bytes: u64,
    pub sha256: String,
}

struct Checked {
    _cache: Cache,
    repository: Repository,
    release: Release,
    target: TargetName,
}

impl Client {
    pub fn https(
        root: Vec<u8>,
        channel: Channel,
        product: Product,
        installed: u64,
        endpoint: &str,
    ) -> Result<Self> {
        let base = Url::parse(endpoint)?;
        let https = Https::new(&base)?;
        Self::new(
            root,
            channel,
            product,
            installed,
            Source::Network(base, https),
        )
    }

    /// Explicit local verification of a release directory. No network
    /// transport is available on this path, even if a URL is supplied.
    pub fn offline(
        root: Vec<u8>,
        channel: Channel,
        product: Product,
        installed: u64,
        path: &Path,
    ) -> Result<Self> {
        let path = path.canonicalize()?;
        ensure!(path.is_dir(), "Choose a release directory.");
        let base = Url::from_directory_path(path)
            .map_err(|_| anyhow::anyhow!("Choose a local release directory."))?;
        ensure!(
            base.host_str().is_none(),
            "Choose a local release directory."
        );
        Self::new(root, channel, product, installed, Source::Offline(base))
    }

    fn new(
        root: Vec<u8>,
        channel: Channel,
        product: Product,
        installed: u64,
        source: Source,
    ) -> Result<Self> {
        ensure!(
            (1..=1024 * 1024).contains(&root.len()),
            "The trusted release metadata is missing or too large."
        );
        Ok(Self {
            root,
            channel,
            product,
            installed,
            source,
        })
    }

    /// Verify the metadata without making a package request.
    pub async fn check(&self, state: &Path) -> Result<Option<Release>> {
        let checked = self.load(state).await?;
        Ok((checked.release.build > self.installed).then_some(checked.release))
    }

    async fn load(&self, state: &Path) -> Result<Checked> {
        let cache = Cache::acquire(state, self.channel, self.product)?;
        let repository = match &self.source {
            Source::Network(base, client) => self.verify(&cache, base, client.clone()).await?,
            Source::Offline(base) => self.verify(&cache, base, FilesystemTransport).await?,
        };
        let (target, release) = self.select(&repository)?;
        cache.record(&repository, &release)?;
        Ok(Checked {
            _cache: cache,
            repository,
            release,
            target,
        })
    }

    async fn verify(
        &self,
        cache: &Cache,
        base: &Url,
        transport: impl Transport + 'static,
    ) -> Result<Repository> {
        let loader =
            RepositoryLoader::new(&self.root, base.join("metadata/")?, base.join("targets/")?)
                .transport(transport)
                .limits(Limits {
                    max_root_updates: 32,
                    max_targets_size: 1024 * 1024,
                    ..Default::default()
                })
                .datastore(cache.metadata());
        timeout(Duration::from_secs(60), loader.load())
            .await
            .context("The update check timed out.")?
            .context("Couldn’t verify the signed release.")
    }

    fn select(&self, repo: &Repository) -> Result<(TargetName, Release)> {
        let targets = &repo.targets().signed;
        ensure!(
            repo.root().signed.consistent_snapshot
                && targets
                    .delegations
                    .as_ref()
                    .is_none_or(|d| d.keys.is_empty() && d.roles.is_empty()),
            "Use a signed Mellow Next release repository with versioned files."
        );
        let mut products = BTreeSet::new();
        let mut chosen = None;
        for (name, info) in &targets.targets {
            let item = Package::parse(self.channel, name)?;
            ensure!(
                self.product.same_repository(item.product, self.channel),
                "Use a separate preview repository for the offline Ladybird lab."
            );
            ensure!(
                products.insert(item.product.id()),
                "The release lists the same package twice."
            );
            ensure!(
                (1..=PACKAGE_LIMIT).contains(&info.length) && info.hashes.sha256.len() == 32,
                "This update has an invalid file size or checksum."
            );
            if item.product == self.product {
                ensure!(
                    item.build >= self.installed,
                    "The available build is older than this installation."
                );
                chosen = Some((
                    name.clone(),
                    Release {
                        channel: self.channel,
                        product: self.product,
                        build: item.build,
                        bytes: info.length,
                        sha256: hex::encode(info.hashes.sha256.as_ref()),
                    },
                ));
            }
        }
        chosen.context("This release has no update package for this platform.")
    }
}
