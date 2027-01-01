//! Website tags and the file that contains them use separate keys. Neither
//! key is usable for another device, account binding or Space grant.
use super::Key;
use crate::Binding;
use anyhow::{Result, anyhow};
use mellow_wire::Id;
use zeroize::Zeroizing;

pub struct PasswordHintKeys {
    tags: Zeroizing<[u8; 32]>,
    file: Key,
}

impl Key {
    /// Called only on the random OS-protected profile key. Never retain the
    /// wrapping key itself or ask the key store to unlock for a website.
    pub fn password_device_key(&self, slot: Id) -> Result<Self> {
        let kdf = hkdf::Hkdf::<sha2::Sha256>::new(Some(slot.as_bytes()), &self.0);
        let mut device = Self([0; 32]);
        kdf.expand(b"Mellow Next / password hints / device / 1", &mut device.0)
            .map_err(|_| anyhow!("Could not prepare device keys."))?;
        Ok(device)
    }

    pub(crate) fn password_hint_keys(
        &self,
        device: &Key,
        binding: Binding,
        space: Id,
        account: Id,
        selector: Id,
        access: Id,
    ) -> Result<PasswordHintKeys> {
        let kdf = hkdf::Hkdf::<sha2::Sha256>::new(Some(&device.0), &self.0);
        let context = |role: &str| {
            serde_json::to_vec(&(
                "password-hints",
                1,
                role,
                binding,
                space,
                account,
                selector,
                access,
            ))
        };
        let mut tags = Zeroizing::new([0; 32]);
        let mut file = Key([0; 32]);
        kdf.expand(&context("tags")?, tags.as_mut())
            .map_err(|_| anyhow!("Could not prepare device keys."))?;
        kdf.expand(&context("file")?, &mut file.0)
            .map_err(|_| anyhow!("Could not prepare device keys."))?;
        Ok(PasswordHintKeys { tags, file })
    }
}

impl PasswordHintKeys {
    pub fn tags(self) -> Zeroizing<[u8; 32]> {
        self.tags
    }

    pub fn seal(&self, bytes: &[u8]) -> Result<Vec<u8>> {
        self.file.seal_bytes(("password-hints", 1), bytes)
    }

    pub fn open(&self, bytes: &[u8]) -> Result<Vec<u8>> {
        self.file.open_bytes(("password-hints", 1), bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mellow_wire::Stream;

    #[test]
    fn hints_bind_both_keys_and_every_scope() {
        let key = Key::generate();
        let device = Key::generate().password_device_key(Id::new_v4()).unwrap();
        let ids = [(); 8].map(|_| Id::new_v4());
        let keys = |key: &Key, device: &Key, values: [Id; 8]| {
            let [
                device_id,
                server,
                scope,
                epoch,
                space,
                account,
                selector,
                access,
            ] = values;
            let binding = Binding {
                device: device_id,
                stream: Stream {
                    server,
                    scope,
                    epoch,
                },
            };
            key.password_hint_keys(device, binding, space, account, selector, access)
                .unwrap()
        };
        let original = keys(&key, &device, ids);
        let payload = original.seal(b"synthetic").unwrap();
        assert_eq!(original.open(&payload).unwrap(), b"synthetic");
        let check = |other: PasswordHintKeys| {
            assert!(other.tags != original.tags);
            assert!(other.open(&payload).is_err());
        };
        check(keys(&Key::generate(), &device, ids));
        check(keys(&key, &Key::generate(), ids));
        for n in 0..ids.len() {
            let mut changed = ids;
            changed[n] = Id::new_v4();
            check(keys(&key, &device, changed));
        }
    }
}
