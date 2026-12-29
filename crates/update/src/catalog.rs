use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::LazyLock;
use tough::TargetName;

static PRODUCTS: LazyLock<BTreeMap<&str, &str>> =
    LazyLock::new(|| serde_json::from_str(include_str!("../products.json")).unwrap());

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Product(&'static str);

impl Product {
    pub fn from_id(id: &str) -> Result<Self> {
        let (&id, _) = PRODUCTS
            .get_key_value(id)
            .context("Unknown Mellow Next package.")?;
        Ok(Self(id))
    }

    pub fn id(self) -> &'static str {
        self.0
    }
    pub fn filename(self) -> &'static str {
        PRODUCTS[self.0]
    }

    // The experimental lab has a separate preview repository. Keep
    // normal clients compatible with the original product catalog.
    pub(super) fn same_repository(self, other: Self, channel: Channel) -> bool {
        const LAB: &str = "ladybird-linux-x64";
        if self.0 == LAB || other.0 == LAB {
            return cfg!(feature = "cli") && channel == Channel::Preview && self == other;
        }
        true
    }

    pub fn desktop() -> Option<Self> {
        let id = match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") => "linux-x64",
            ("windows", "x86_64") => "windows-x64",
            ("macos", "aarch64") => "macos-arm64",
            ("macos", "x86_64") => "macos-x64",
            _ => return None,
        };
        Self::from_id(id).ok()
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Preview,
    Stable,
}

impl fmt::Display for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Preview => "preview",
            Self::Stable => "stable",
        })
    }
}

#[derive(Clone, Debug)]
pub(super) struct Package {
    pub(super) build: u64,
    pub(super) product: Product,
}

impl Package {
    // All target names are constructed by the signer. Never use a URL,
    // a path from metadata or a Content-Disposition header as a local name.
    pub(super) fn parse(channel: Channel, target: &TargetName) -> Result<Self> {
        let mut parts = target.raw().splitn(3, '-');
        let track = parts.next().unwrap();
        let number = parts.next().unwrap_or_default();
        let name = parts.next().unwrap_or_default();
        let build: u64 = number.parse().context("Missing or invalid build number.")?;
        ensure!(
            track == channel.to_string()
                && build > 0
                && build.to_string() == number
                && target.raw() == target.resolved(),
            "The release has an unexpected channel, build number or file name."
        );
        let product = PRODUCTS
            .iter()
            .find_map(|(&id, &file)| (file == name).then_some(Product(id)))
            .context("The release lists an unknown package.")?;
        Ok(Self { build, product })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_canonical_target_per_product() {
        for (&key, &value) in &*PRODUCTS {
            let name = TargetName::new(format!("preview-16-{value}")).unwrap();
            let package = Package::parse(Channel::Preview, &name).unwrap();
            assert_eq!(package.product, Product::from_id(key).unwrap());
            assert_eq!(package.product.filename(), value);
            assert_eq!(package.build, 16);
            assert!(Package::parse(Channel::Stable, &name).is_err());
        }
    }

    #[test]
    fn the_offline_lab_cannot_share_a_desktop_release() {
        let lab = Product::from_id("ladybird-linux-x64").unwrap();
        let desktop = Product::from_id("linux-x64").unwrap();
        assert_ne!(Product::desktop(), Some(lab));
        assert_eq!(
            lab.same_repository(lab, Channel::Preview),
            cfg!(feature = "cli")
        );
        assert!(!lab.same_repository(lab, Channel::Stable));
        for track in [Channel::Preview, Channel::Stable] {
            assert!(!lab.same_repository(desktop, track));
            assert!(!desktop.same_repository(lab, track));
            assert!(desktop.same_repository(Product::from_id("android").unwrap(), track));
        }
    }

    #[test]
    fn ambiguous_builds_paths_and_pairing_packages_are_never_update_targets() {
        let product = Product::from_id("windows-x64").unwrap();
        for bad in [
            "0",
            "-1",
            "00",
            "02",
            "+2",
            "2/..",
            "2%2F",
            "1/demo",
            "18446744073709551616",
        ] {
            let raw = format!("stable-{bad}-{}", product.filename());
            if let Ok(name) = TargetName::new(raw) {
                assert!(Package::parse(Channel::Stable, &name).is_err());
            }
        }
        for file in [
            "Mellow-Next-Windows.zip",
            "Mellow-Next.apk",
            "./Mellow-Next-Personal.apk",
            "../keys.pem",
            "Mellow-Next-Personal.apk.",
        ] {
            let name = TargetName::new(format!("stable-1-{file}")).unwrap();
            assert!(Package::parse(Channel::Stable, &name).is_err());
        }
    }
}
