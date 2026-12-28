//! Check the full unpacked tree before allowing CEF to see the extension.
//! Paths are relative ASCII, sorted as bytes. Each is followed by a NUL
//! and the 32-byte SHA-256 digest of the file. The build independently
//! checks the upstream Chromium ZIP before extracting it.
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

const FINGERPRINT: [u8; 32] = [
    0x62, 0x5d, 0xe6, 0xcc, 0xf8, 0x4b, 0xbc, 0x8b, 0x67, 0x55, 0xaf, 0xe0, 0x8c, 0xdc, 0xc4, 0xa4,
    0x00, 0x0a, 0xa8, 0x2e, 0xa4, 0x27, 0x70, 0x3d, 0x5d, 0xcc, 0x29, 0xeb, 0x88, 0x05, 0xc2, 0x9b,
];
const FILES: usize = 669;
const DIRECTORIES: usize = 123;
const BYTES: u64 = 14_997_995;

#[derive(Default)]
struct Package {
    files: BTreeMap<String, [u8; 32]>,
    directories: usize,
    bytes: u64,
}

impl Package {
    fn visit(&mut self, root: &Path, path: &Path) -> Result<()> {
        let metadata = path.symlink_metadata()?;
        ensure!(
            metadata.mode() & 0o022 == 0,
            "Other users can modify the uBlock Origin files."
        );
        let name = path.strip_prefix(root)?.as_os_str().as_encoded_bytes();
        ensure!(
            name.len() <= 80 && name.is_ascii() && !name.contains(&b'\\'),
            "Unexpected uBlock Origin file name."
        );
        if metadata.is_dir() {
            self.directories += 1;
            ensure!(
                self.directories <= DIRECTORIES,
                "Too many uBlock Origin directories."
            );
            for entry in path.read_dir()? {
                self.visit(root, &entry?.path())?;
            }
            return Ok(());
        }
        ensure!(
            metadata.is_file()
                && metadata.nlink() == 1
                && metadata.len() <= 2_500_000
                && self.files.len() < FILES,
            "Unexpected uBlock Origin file."
        );
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(metadata.len() + 1)
            .read_to_end(&mut bytes)?;
        self.bytes += metadata.len();
        ensure!(
            bytes.len() as u64 == metadata.len() && self.bytes <= BYTES,
            "Unexpected uBlock Origin file size."
        );
        self.files.insert(
            std::str::from_utf8(name)?.to_owned(),
            Sha256::digest(bytes).into(),
        );
        Ok(())
    }

    fn digest(self) -> [u8; 32] {
        let mut hash = Sha256::new();
        for (name, digest) in self.files {
            hash.update(name);
            hash.update([0]);
            hash.update(digest);
        }
        hash.finalize().into()
    }
}

pub(super) fn check(root: &Path) -> Result<()> {
    let mut package = Package::default();
    package.visit(root, root)?;
    ensure!(
        package.files.len() == FILES
            && package.directories == DIRECTORIES
            && package.bytes == BYTES
            && package.digest() == FINGERPRINT,
        "Expected the official uBlock Origin 1.78.2 Chromium package."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn only_regular_private_files_enter_the_inventory() -> Result<()> {
        let path = std::env::temp_dir().join(format!("mellow-ubo-{}", std::process::id()));
        fs::create_dir(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        let file = path.join("manifest.json");
        fs::write(&file, "{}")?;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
        let mut tree = Package::default();
        tree.visit(&path, &path)?;
        assert_eq!(tree.files.len(), 1);
        assert!(check(&path).is_err());
        let hash = tree.digest();
        fs::write(&file, "[]")?;
        let mut tree = Package::default();
        tree.visit(&path, &path)?;
        assert_ne!(hash, tree.digest());
        let link = path.join("another");
        symlink(&file, &link)?;
        assert!(Package::default().visit(&path, &path).is_err());
        fs::remove_file(&link)?;
        fs::hard_link(&file, &link)?;
        assert!(Package::default().visit(&path, &path).is_err());
        fs::remove_file(&link)?;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o620))?;
        assert!(Package::default().visit(&path, &path).is_err());
        fs::remove_dir_all(path)?;
        Ok(())
    }
}
