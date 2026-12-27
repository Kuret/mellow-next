use anyhow::{Context, Result, ensure};
use mellow_relay::Log;
use mellow_wire::link::LinkCode;
use std::{io::Write, path::Path};

pub(super) fn write_code(db: &Path, endpoint: &str, output: &Path, reissue: bool) -> Result<()> {
    ensure!(
        LinkCode::supports(endpoint),
        "Use a relay address like wss://host/v1/live."
    );
    ensure!(
        !output.try_exists()? && db != output,
        "Choose a new file for the setup code."
    );
    let dir = output
        .parent()
        .context("Select a file for the setup code.")?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    let mut relay = if reissue {
        Log::open(db)?
    } else {
        Log::create(db)?
    };
    let code = relay.first_device(endpoint, reissue)?.encode();
    file.write_all(code.as_bytes())?;
    file.write_all(b"\n")?;
    file.as_file().sync_all()?;
    file.persist_noclobber(output)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn setup_writes_a_private_file_without_replacing_prior_data() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("relay.sqlite");
        let code = temp.path().join("first.txt");
        let site = "wss://sync.example/v1/live";
        assert!(write_code(&path, "ws://site.example/v1/live", &code, false).is_err());
        assert!(!path.exists() && !code.exists());
        fs::write(&code, "keep")?;
        assert!(write_code(&path, site, &code, false).is_err());
        assert_eq!(fs::read_to_string(&code)?, "keep");
        assert!(!path.exists());
        let next = temp.path().join("unused");
        write_code(&path, site, &next, false)?;
        let parsed = LinkCode::parse(&fs::read_to_string(&next)?).unwrap();
        assert_eq!(parsed.endpoint, site);
        assert!(parsed.transfer_key().is_none());
        assert!(write_code(&path, site, &code, true).is_err());
        let reissued = temp.path().join("renewed");
        assert!(write_code(&path, site, &reissued, false).is_err());
        write_code(&path, site, &reissued, true)?;
        let renewed = LinkCode::parse(&fs::read_to_string(&reissued)?).unwrap();
        assert_eq!(renewed.stream, parsed.stream);
        assert!(parsed.ticket() != renewed.ticket());
        #[cfg(unix)]
        for file in [path, next, reissued] {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(fs::metadata(file)?.mode() & 0o077, 0);
        }
        Ok(())
    }
}
