//! Every isolated Space owns a random stream key. The ordinary vault can
//! open only its own format, never a password-protected stream.
use super::Key;
use anyhow::{Result, anyhow, ensure};
use argon2::{Algorithm, Argon2, Block, Params, Version};
use mellow_model::ProtectedSpace;
use mellow_wire::{Id, Stream};
use rand::{RngCore, rngs::OsRng};
use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

fn normalized(password: &str) -> Option<Zeroizing<String>> {
    if password.len() > 4096 || password.chars().any(char::is_control) {
        return None;
    }
    let mut text = Zeroizing::new(String::with_capacity(password.len()));
    text.extend(password.nfc());
    (!text.trim().is_empty() && (15..=256).contains(&text.chars().count())).then_some(text)
}

// RFC 9106 section 4, second recommended Argon2id profile. Parameters are
// fixed by the local format version and cannot be supplied by another peer.
fn wrapping_key(password: &str, salt: &[u8; 16]) -> Result<Key> {
    let password = normalized(password)
        .ok_or_else(|| anyhow!("Choose a password of 15 to 256 characters."))?;
    let params = Params::new(65536, 3, 4, Some(32))?;
    let count = params.block_count();
    let mut blocks = Zeroizing::new(Vec::new());
    blocks.try_reserve_exact(count)?;
    blocks.resize_with(count, Block::new);
    let mut key = Key([0; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params).hash_password_into_with_memory(
        password.as_bytes(),
        salt,
        &mut key.0,
        blocks.as_mut_slice(),
    )?;
    Ok(key)
}

fn context(parent: Stream, entry: &ProtectedSpace) -> impl serde::Serialize + use<> {
    (
        "mellow-space-key",
        entry.format,
        parent,
        entry.id,
        entry.epoch,
        entry.salt,
    )
}

fn new_entry(format: u8) -> Result<ProtectedSpace> {
    let mut entry = ProtectedSpace {
        id: Id::new_v4(),
        epoch: Id::new_v4(),
        salt: [0; 16],
        format,
        wrapped: String::new(),
    };
    OsRng.try_fill_bytes(&mut entry.salt)?;
    Ok(entry)
}

impl Key {
    fn wrap_space_key(
        &self,
        parent: Stream,
        mut entry: ProtectedSpace,
    ) -> Result<(ProtectedSpace, Key)> {
        let key = Key::generate();
        let value = Zeroizing::new(key.encode());
        entry.wrapped = self.seal(context(parent, &entry), &*value)?;
        Ok((entry, key))
    }

    fn unwrap_space_key(&self, parent: Stream, entry: &ProtectedSpace) -> Result<Key> {
        let value = Zeroizing::new(self.open::<String>(context(parent, entry), &entry.wrapped)?);
        Key::decode(&value)
    }

    pub(crate) fn isolate_space(&self, parent: Stream) -> Result<(ProtectedSpace, Key)> {
        self.wrap_space_key(parent, new_entry(ProtectedSpace::VAULT)?)
    }

    pub(crate) fn open_isolated(&self, parent: Stream, entry: &ProtectedSpace) -> Result<Key> {
        ensure!(
            entry.format == ProtectedSpace::VAULT && entry.valid(),
            "Invalid isolated Space."
        );
        self.unwrap_space_key(parent, entry)
    }

    // Retain the stable object ID for historical references and generate a
    // fresh epoch, salt and data key. A password Space cannot change policy.
    #[cfg(all(feature = "restore", target_os = "linux"))]
    pub(crate) fn renew_space(
        &self,
        parent: Stream,
        original: &ProtectedSpace,
        password: Option<&str>,
    ) -> Result<(ProtectedSpace, Key)> {
        let mut entry = new_entry(original.format)?;
        entry.id = original.id;
        let password_key;
        let wrapper = match (entry.format, password) {
            (ProtectedSpace::VAULT, None) => self,
            (ProtectedSpace::PASSWORD, Some(secret)) => {
                password_key = wrapping_key(secret, &entry.salt)?;
                &password_key
            }
            _ => return Err(anyhow!("The Space protection setting has changed.")),
        };
        let (entry, _) = wrapper.wrap_space_key(parent, entry)?;
        let key = wrapper.unwrap_space_key(parent, &entry)?;
        Ok((entry, key))
    }

    pub fn valid_space_password(password: &str) -> bool {
        normalized(password).is_some()
    }

    pub fn protect_space(parent: Stream, password: &str) -> Result<(ProtectedSpace, Key)> {
        let entry = new_entry(ProtectedSpace::PASSWORD)?;
        wrapping_key(password, &entry.salt)?.wrap_space_key(parent, entry)
    }

    pub fn open_space(parent: Stream, entry: &ProtectedSpace, password: &str) -> Result<Key> {
        ensure!(
            entry.format == ProtectedSpace::PASSWORD && entry.valid(),
            "Invalid protected Space."
        );
        wrapping_key(password, &entry.salt)?.unwrap_space_key(parent, entry)
    }
}

// A separate offline file contains the password-derived wrapping key
// encrypted for this vault and this exact directory entry. Never write it
// into the journal, a checkpoint, the server backup or the new relay.
#[cfg(all(feature = "restore", target_os = "linux"))]
impl Key {
    pub(crate) fn make_backup_key(
        &self,
        parent: Stream,
        entry: &ProtectedSpace,
        password: &str,
    ) -> Result<Zeroizing<String>> {
        ensure!(entry.format == ProtectedSpace::PASSWORD && entry.valid());
        let wrapper = wrapping_key(password, &entry.salt)?;
        // Authenticate the password before issuing any recovery material.
        wrapper.unwrap_space_key(parent, entry)?;
        let value = Zeroizing::new(wrapper.encode());
        Ok(Zeroizing::new(self.seal(
            ("mellow-space-backup", 1, parent, entry),
            &*value,
        )?))
    }

    pub(crate) fn recover_backup_key(
        &self,
        parent: Stream,
        entry: &ProtectedSpace,
        sealed: &str,
    ) -> Result<Key> {
        ensure!(entry.format == ProtectedSpace::PASSWORD && entry.valid());
        let value =
            Zeroizing::new(self.open::<String>(("mellow-space-backup", 1, parent, entry), sealed)?);
        // Verify even an empty Space against the original password envelope.
        Self::decode(&value)?.unwrap_space_key(parent, entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASS: &str = "the river café by the old station";

    #[cfg(all(feature = "restore", target_os = "linux"))]
    #[test]
    fn an_offline_file_needs_the_right_vault_and_exact_protected_directory_entry() -> Result<()> {
        let parent = Stream {
            server: Id::new_v4(),
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
        };
        let vault = Key::generate();
        let (entry, key) = Key::protect_space(parent, PASS)?;
        let (other, _) = Key::protect_space(parent, PASS)?;
        let (isolated, _) = vault.isolate_space(parent)?;
        assert!(
            vault
                .make_backup_key(parent, &entry, "a different password")
                .is_err()
        );
        assert!(vault.make_backup_key(parent, &isolated, PASS).is_err());
        let file = vault.make_backup_key(parent, &entry, PASS)?;
        assert!(file != vault.make_backup_key(parent, &entry, PASS)?);
        assert!(vault.recover_backup_key(parent, &entry, &file)?.0 == key.0);
        assert!(vault.recover_backup_key(parent, &other, &file).is_err());
        assert!(vault.recover_backup_key(parent, &isolated, &file).is_err());
        assert!(
            Key::generate()
                .recover_backup_key(parent, &entry, &file)
                .is_err()
        );
        assert!(
            vault
                .recover_backup_key(
                    Stream {
                        epoch: Id::new_v4(),
                        ..parent
                    },
                    &entry,
                    &file
                )
                .is_err()
        );
        assert!(vault.open_isolated(parent, &entry).is_err());
        // A caller with only the vault can create a valid outer envelope.
        // The independent inner check must still fail.
        let unrelated = vault.seal(
            ("mellow-space-backup", 1, parent, &entry),
            &Key::generate().encode(),
        )?;
        assert!(
            vault
                .recover_backup_key(parent, &entry, &unrelated)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn passwords_use_normalized_character_counts_without_trimming() {
        for bad in [
            "",
            "too short",
            "              ",
            "12345678901234",
            "abcdefghij\n1234567",
        ] {
            assert!(!Key::valid_space_password(bad));
        }
        assert!(!Key::valid_space_password(&"🌊".repeat(257)));
        assert!(Key::valid_space_password(&"🌊".repeat(256)));
        assert!(Key::valid_space_password(" 12345678901234"));
        assert!(!Key::valid_space_password(&"e\u{301}".repeat(14)));
    }

    #[test]
    fn only_the_owning_vault_can_open_an_isolated_stream() {
        let parent = Stream {
            server: Id::new_v4(),
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
        };
        let vault = Key::generate();
        let (entry, key) = vault.isolate_space(parent).unwrap();
        let parsed = serde_json::from_slice(&serde_json::to_vec(&entry).unwrap()).unwrap();
        assert!(vault.open_isolated(parent, &parsed).unwrap().0 == key.0);
        assert!(key.0 != vault.0);
        assert!(Key::generate().open_isolated(parent, &entry).is_err());
        assert!(Key::open_space(parent, &entry, PASS).is_err());
        let elsewhere = Stream {
            scope: Id::new_v4(),
            ..parent
        };
        assert!(vault.open_isolated(elsewhere, &entry).is_err());
        let moved = ProtectedSpace {
            epoch: Id::new_v4(),
            ..entry.clone()
        };
        assert!(vault.open_isolated(parent, &moved).is_err());
        let relabeled = ProtectedSpace {
            format: ProtectedSpace::PASSWORD,
            ..entry
        };
        assert!(vault.open_isolated(parent, &relabeled).is_err());
        assert!(
            vault
                .open::<String>(context(parent, &relabeled), &relabeled.wrapped)
                .is_err()
        );
    }

    #[test]
    fn protected_reference_authenticates_the_directory_and_both_stream_identities() {
        let parent = Stream {
            server: Id::new_v4(),
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
        };
        let (entry, key) = Key::protect_space(parent, PASS).unwrap();
        assert!(Key::generate().open_isolated(parent, &entry).is_err());
        let value = serde_json::to_string(&entry).unwrap();
        assert!(!value.contains(PASS) && !value.contains(&key.encode()));
        let parsed = serde_json::from_str(&value).unwrap();
        let decoded =
            Key::open_space(parent, &parsed, "the river cafe\u{301} by the old station").unwrap();
        assert!(key.0 == decoded.0);
        assert!(Key::open_space(parent, &entry, &format!("{PASS} ")).is_err());
        let other_parent = Stream {
            epoch: Id::new_v4(),
            ..parent
        };
        assert!(Key::open_space(other_parent, &entry, PASS).is_err());
        let other = ProtectedSpace {
            id: Id::new_v4(),
            ..entry
        };
        assert!(Key::open_space(parent, &other, PASS).is_err());
    }
}
