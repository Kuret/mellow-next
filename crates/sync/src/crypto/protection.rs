//! Password protection wraps an independent random stream key. The ordinary
//! profile can enumerate its opaque references but cannot unwrap a child key.
use super::Key;
use anyhow::{Result, anyhow, ensure};
use argon2::{Algorithm, Argon2, Block, Params, Version};
use mellow_model::ProtectedSpace;
use mellow_wire::{Id, Stream};
use rand::{RngCore, rngs::OsRng};
use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

const FORMAT: u8 = 1;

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
        FORMAT,
        parent,
        entry.id,
        entry.epoch,
        entry.salt,
    )
}

impl Key {
    pub fn valid_space_password(password: &str) -> bool {
        normalized(password).is_some()
    }

    pub fn protect_space(parent: Stream, password: &str) -> Result<(ProtectedSpace, Key)> {
        let mut entry = ProtectedSpace {
            id: Id::new_v4(),
            epoch: Id::new_v4(),
            salt: [0; 16],
            format: FORMAT,
            wrapped: String::new(),
        };
        OsRng.try_fill_bytes(&mut entry.salt)?;
        let wrapping = wrapping_key(password, &entry.salt)?;
        let key = Key::generate();
        let value = Zeroizing::new(key.encode());
        entry.wrapped = wrapping.seal(context(parent, &entry), &*value)?;
        Ok((entry, key))
    }

    pub fn open_space(parent: Stream, entry: &ProtectedSpace, password: &str) -> Result<Key> {
        ensure!(
            entry.format == FORMAT && entry.valid(),
            "Invalid protected Space."
        );
        let wrapping = wrapping_key(password, &entry.salt)?;
        let value =
            Zeroizing::new(wrapping.open::<String>(context(parent, entry), &entry.wrapped)?);
        Key::decode(&value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASS: &str = "the river café by the old station";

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
    fn protected_reference_authenticates_the_directory_and_both_stream_identities() {
        let parent = Stream {
            server: Id::new_v4(),
            scope: Id::new_v4(),
            epoch: Id::new_v4(),
        };
        let (entry, key) = Key::protect_space(parent, PASS).unwrap();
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
