//! Activate only a signed Linux archive in the installation this command
//! was started from. The package supplies no install script or arguments.
use anyhow::{Context, Result, ensure};
use mellow_update::{Client, Release};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const TOOL: &str = "mellow-relay-update";
const STORE: &str = ".mellow-next-relay";
const INSTALLER: &str = include_str!("../../../../scripts/install-relay.sh.in");
const LOCATION: &str = "Run the current copy of this command installed by the one-line installer.";

#[derive(Debug)]
pub struct Installation {
    bin: PathBuf,
    generation: String,
}

pub fn active() -> Result<Installation> {
    locate(&std::env::current_exe()?).context(LOCATION)
}

fn locate(program: &Path) -> Result<Installation> {
    let dir = program.parent().context(LOCATION)?;
    let store = dir.parent().context(LOCATION)?;
    let bin = store.parent().context(LOCATION)?;
    let generation = dir.file_name().and_then(|n| n.to_str()).context(LOCATION)?;
    ensure!(
        generation.len() == 64
            && generation
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            && program == dir.join(TOOL)
            && store == bin.join(STORE)
            && fs::read_link(store.join("current"))? == Path::new(generation)
            && fs::read_link(bin.join(TOOL))? == Path::new(STORE).join("current").join(TOOL),
        "{LOCATION}"
    );
    Ok(Installation {
        bin: bin.to_owned(),
        generation: generation.to_owned(),
    })
}

impl Installation {
    pub async fn apply(&self, client: &Client, state: &Path, release: &Release) -> Result<()> {
        ensure!(
            release.product == super::product(false)?,
            "This update is not a Linux relay package."
        );
        let work = tempfile::Builder::new()
            .prefix("package-")
            .tempdir_in(state)?;
        let signed = client
            .download(state, release, work.path(), |_| true)
            .await?;
        fs::rename(signed, work.path().join(release.product.filename()))?;
        let expected = format!(
            "{} {} {}",
            release.product.id(),
            release.channel,
            release.build
        );

        // Only a lowercase SHA-256 from the signed metadata enters the shell
        // program. All paths are arguments. The installer uses a local copy,
        // rechecks the digest, then checks the new command's own build ID.
        ensure!(
            release.sha256.len() == 64 && release.sha256.bytes().all(|c| c.is_ascii_hexdigit())
        );
        let archive = match std::env::consts::ARCH {
            "x86_64" => "@SHA256_X64@",
            "aarch64" => "@SHA256_ARM64@",
            _ => anyhow::bail!("Use an x64 or ARM64 Linux host."),
        };
        let script = INSTALLER.replace(archive, &release.sha256);
        let result = Command::new("/bin/sh")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("MELLOW_INSTALL_DIR", &self.bin)
            .env("MELLOW_UPDATE_PREVIOUS", &self.generation)
            .env("MELLOW_UPDATE_ID", expected)
            .arg("-c")
            .arg(script)
            .arg("mellow-relay-update")
            .arg("--from")
            .arg(work.path())
            .stdin(Stdio::null())
            .status()?;
        ensure!(
            result.success(),
            "The relay installer stopped before completing the upgrade."
        );
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn only_a_command_in_the_active_release_can_switch() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let bin = temp.path();
        let store = bin.join(STORE);
        let generation = "09ac".repeat(16);
        let app = store.join(&generation).join(TOOL);
        fs::create_dir_all(app.parent().unwrap())?;
        fs::write(&app, [])?;
        symlink(&generation, store.join("current"))?;
        assert!(locate(&app).is_err());
        symlink(Path::new(STORE).join("current").join(TOOL), bin.join(TOOL))?;
        let found = locate(&app)?;
        assert_eq!(found.bin, bin);
        assert_eq!(found.generation, generation);
        fs::remove_file(store.join("current"))?;
        symlink("cb".repeat(32), store.join("current"))?;
        assert!(locate(&app).is_err());
        assert!(locate(&bin.join(TOOL)).is_err());
        Ok(())
    }
}
