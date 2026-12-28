use super::{Client, Release, Source};
use anyhow::{Context, Result, ensure};
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use tempfile::{Builder, NamedTempFile};
use tokio::io::AsyncWriteExt;

impl Client {
    /// Check again at confirmation. If either the build or the signed bytes
    /// changed, show the user the new release before fetching anything.
    pub async fn download(
        &self,
        state: &Path,
        expected: &Release,
        destination: &Path,
        progress: impl Fn(u64) -> bool,
    ) -> Result<PathBuf> {
        let checked = self.load(state).await?;
        ensure!(
            &checked.release == expected && expected.build > self.installed,
            "The release changed. Check for updates again."
        );
        let destination = destination.canonicalize()?;
        ensure!(destination.is_dir(), "Choose a download folder.");
        let name = checked.target.raw().to_owned();
        let path = destination.join(&name);
        ensure!(!path.try_exists()?, "This update file already exists.");
        let mut builder = Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let staging = builder.prefix(".mellow-update-").tempdir_in(&destination)?;
        let staged = Builder::new()
            .prefix("part-")
            .suffix(&format!(".{}", self.product.filename()))
            .tempfile_in(staging.path())?;
        let mut output = tokio::fs::File::from_std(staged.reopen()?);
        ensure!(progress(0), "Download cancelled.");
        let stream = checked
            .repository
            .read_target(&checked.target)
            .await?
            .context("The update package is missing.")?;
        tokio::pin!(stream);
        let mut written = 0u64;
        // TUF authenticates the streamed target at EOF. Never expose a
        // partial file as a release, even at the expected byte count.
        while let Some(next) = stream.next().await {
            let bytes = next.context("Couldn’t verify the update file.")?;
            written += bytes.len() as u64;
            ensure!(written <= expected.bytes, "The update file is too large.");
            output.write_all(&bytes).await?;
            ensure!(progress(written), "Download cancelled.");
        }
        ensure!(
            written == expected.bytes,
            "The update download is incomplete."
        );
        output.flush().await?;
        output.sync_all().await?;
        drop(output);

        let origin = match &self.source {
            Source::Network(base, _) => Some(base.origin().ascii_serialization()),
            Source::Offline(_) => None,
        };
        let approved = expected.clone();
        let finished =
            tokio::task::spawn_blocking(move || validate(staged, origin, &name, &approved))
                .await??;
        ensure!(progress(written), "Download cancelled.");
        finished.persist_noclobber(&path)?;
        #[cfg(unix)]
        File::open(&destination)?.sync_all()?;
        Ok(path)
    }
}

fn validate(
    staged: NamedTempFile,
    origin: Option<String>,
    name: &str,
    approved: &Release,
) -> Result<tempfile::TempPath> {
    let path = if let Some(source) = origin {
        mellow_downloads::quarantine(staged, &source, name)?
    } else {
        staged.into_temp_path()
    };
    // Attachment services may quarantine, delete or rewrite a file. Verify
    // the actual file left by the OS before its atomic, no-clobber rename.
    let meta = fs::symlink_metadata(&path)?;
    ensure!(
        meta.is_file() && meta.len() == approved.bytes,
        "The downloaded update changed."
    );
    let mut sha = Sha256::new();
    let mut file = File::open(&path)?;
    let mut buffer = vec![0; 128 * 1024];
    let mut bytes = 0;
    while bytes <= approved.bytes {
        let n = std::io::Read::read(&mut file, &mut buffer)?;
        if n == 0 {
            break;
        }
        sha.update(&buffer[..n]);
        bytes += n as u64;
    }
    ensure!(
        bytes == approved.bytes && hex::encode(sha.finalize()) == approved.sha256,
        "The downloaded update changed."
    );
    Ok(path)
}
