//! The Linux host's release client. This program never runs inside the
//! network-facing relay, opens its database or connects to a Docker socket.
mod install;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use mellow_update::{DISTRIBUTION, Distribution, Product, Release};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

#[derive(Parser)]
/// Check signed updates for this Linux host.
struct Args {
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Show the release channel and build, or manual download status. Works offline.
    Status,
    /// Check for a newer Linux package or list the latest Docker image.
    Check {
        #[arg(long)]
        docker: bool,
    },
    /// Install a Linux build from the last check without restarting a running relay.
    Install { build: u64 },
    /// Save a build from the last check without installing it.
    Download {
        build: u64,
        /// Existing directory for the verified archive.
        directory: PathBuf,
        #[arg(long)]
        docker: bool,
    },
}

fn product_for(os: &str, arch: &str, docker: bool) -> Result<Product> {
    let name = match (os, arch, docker) {
        ("linux", "x86_64", false) => "relay-linux-x64",
        ("linux", "x86_64", true) => "relay-docker-amd64",
        ("linux", "aarch64", false) => "relay-linux-arm64",
        ("linux", "aarch64", true) => "relay-docker-arm64",
        _ => anyhow::bail!("Use an x64 or ARM64 Linux host."),
    };
    Product::from_id(name)
}

fn product(docker: bool) -> Result<Product> {
    product_for(std::env::consts::OS, std::env::consts::ARCH, docker)
}

fn identity(package: Product, dist: Distribution) -> String {
    format!("{} {} {}", package.id(), dist.channel, dist.build)
}

// Keep receipts across installs, separately from the service's data or backups.
fn state_path() -> Result<PathBuf> {
    let root = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".local/state"))
        })
        .context("Set HOME or XDG_STATE_HOME to an absolute path.")?;
    Ok(root.join("mellow-next/relay-updates"))
}

struct State {
    _lock: File,
    dir: PathBuf,
    offer: PathBuf,
}

impl State {
    fn open(dir: PathBuf, distribution: Distribution, package: Product) -> Result<Self> {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(&dir)?;
        let metadata = dir.symlink_metadata()?;
        ensure!(
            metadata.is_dir(),
            "The update path must be a private directory."
        );
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(
                metadata.mode() & 0o077 == 0 && metadata.uid() == fs::metadata("/proc/self")?.uid(),
                "Only you should have access to the update directory."
            );
        }
        let lock = File::open(&dir)?;
        lock.try_lock()
            .context("Another relay update is in progress.")?;
        let offer = dir.join(format!("{}-{}.offer", distribution.channel, package.id()));
        Ok(Self {
            _lock: lock,
            dir,
            offer,
        })
    }

    fn remember(&self, release: &Release) -> Result<()> {
        let mut file = NamedTempFile::new_in(&self.dir)?;
        file.write_all(approval(release).as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(&self.offer)?;
        File::open(&self.dir)?.sync_all()?;
        Ok(())
    }

    fn forget(&self) -> Result<()> {
        if let Err(error) = fs::remove_file(&self.offer)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Err(error.into());
        }
        Ok(())
    }
}

fn approval(release: &Release) -> String {
    format!(
        "{} {} {} {} {}\n",
        release.channel,
        release.product.id(),
        release.build,
        release.bytes,
        release.sha256
    )
}

fn confirm(path: &Path, build: u64, release: &Release) -> Result<()> {
    ensure!(
        build == release.build
            && fs::read_to_string(path).is_ok_and(|saved| saved == approval(release)),
        "This build doesn’t match the last check. Check for updates again."
    );
    Ok(())
}

fn main() -> Result<()> {
    let args = Args::parse();
    let docker = match &args.command {
        Action::Status => {
            let item = product(false)?;
            match DISTRIBUTION {
                Some(dist) => println!("{}", identity(item, dist)),
                None => println!("{} manual", item.id()),
            }
            return Ok(());
        }
        Action::Install { .. } => false,
        Action::Check { docker } | Action::Download { docker, .. } => *docker,
    };
    let dist = DISTRIBUTION.context(
        "This package has no release channel. Get a fresh installer from the original download page.",
    )?;
    update(args, docker, dist)
}

#[tokio::main(flavor = "current_thread")]
async fn update(args: Args, docker: bool, mut dist: Distribution) -> Result<()> {
    let package = product(docker)?;
    if docker {
        // The build of this tool says nothing about the installed Docker image.
        // TUF and the per-product receipt still reject older metadata and builds.
        dist.build = 0;
    }
    let state = State::open(state_path()?, dist, package)?;
    let client = dist.client(package)?;
    let Some(release) = client.check(&state.dir).await? else {
        state.forget()?;
        ensure!(
            matches!(args.command, Action::Check { .. }),
            "No newer build is available."
        );
        println!("This relay package is up to date.");
        return Ok(());
    };
    match args.command {
        Action::Status => unreachable!(),
        Action::Check { .. } => {
            state.remember(&release)?;
            println!(
                "{} {} build {} ({} bytes)",
                package.id(),
                release.channel,
                release.build,
                release.bytes
            );
            println!("SHA-256  {}", release.sha256);
            let option = if docker { " --docker" } else { "" };
            println!("mellow-relay-update download {} .{option}", release.build);
            if !docker && install::active().is_ok() {
                println!("Back up the relay before installing this build.");
                println!("mellow-relay-update install {}", release.build);
            }
        }
        Action::Install { build } => {
            confirm(&state.offer, build, &release)?;
            let current = install::active()?;
            current.apply(&client, &state.dir, &release).await?;
            state.forget()?;
        }
        Action::Download {
            build, directory, ..
        } => {
            confirm(&state.offer, build, &release)?;
            let path = client
                .download(&state.dir, &release, &directory, |_| true)
                .await?;
            println!("{}", path.display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_update::Channel;

    #[test]
    fn only_linux_release_names_are_selected() -> Result<()> {
        for (cpu, native, docker) in [
            ("x86_64", "relay-linux-x64", "relay-docker-amd64"),
            ("aarch64", "relay-linux-arm64", "relay-docker-arm64"),
        ] {
            assert_eq!(product_for("linux", cpu, false)?.id(), native);
            assert_eq!(product_for("linux", cpu, true)?.id(), docker);
        }
        assert!(product_for("macos", "aarch64", false).is_err());
        assert!(product_for("linux", "x86", true).is_err());
        Ok(())
    }

    #[test]
    fn a_build_number_only_confirms_the_exact_offer() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let saved = dir.path().join("offer");
        let mut release = Release {
            channel: Channel::Stable,
            product: product_for("linux", "aarch64", false)?,
            build: 23,
            bytes: 42,
            sha256: "ab".repeat(32),
        };
        assert!(confirm(&saved, 23, &release).is_err());
        fs::write(&saved, approval(&release))?;
        confirm(&saved, 23, &release)?;
        assert!(confirm(&saved, 24, &release).is_err());
        release.sha256 = "cd".repeat(32);
        assert!(confirm(&saved, 23, &release).is_err());
        release.sha256 = "ab".repeat(32);
        release.product = product_for("linux", "aarch64", true)?;
        assert!(confirm(&saved, 23, &release).is_err());
        Ok(())
    }
}
