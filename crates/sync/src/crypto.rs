mod hints;
pub use hints::PasswordHintKeys;
mod protection;

use anyhow::{Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use rand::{RngCore, rngs::OsRng};
use serde::{Serialize, de::DeserializeOwned};
use zeroize::{ZeroizeOnDrop, Zeroizing};

#[derive(ZeroizeOnDrop)]
pub struct Key([u8; 32]);

impl Key {
    pub fn generate() -> Self {
        let mut bytes = [0; 32];
        OsRng.fill_bytes(&mut bytes);
        Self(bytes)
    }

    pub fn decode(s: &str) -> Result<Self> {
        let bytes = Zeroizing::new(URL_SAFE_NO_PAD.decode(s)?);
        ensure!(bytes.len() == 32, "Wrong key length.");
        let mut key = Self([0; 32]);
        key.0.copy_from_slice(&bytes);
        Ok(key)
    }

    pub fn encode(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.0)
    }

    /// Transport can authenticate handoffs while the vault is locked.
    /// No browser record is encrypted with this subkey.
    pub(crate) fn management(&self, stream: mellow_wire::Stream) -> Result<Self> {
        let mut key = Self([0; 32]);
        let kdf = hkdf::Hkdf::<sha2::Sha256>::new(Some(stream.server.as_bytes()), &self.0);
        kdf.expand(b"Mellow Next / personal device management / 1", &mut key.0)
            .map_err(|_| anyhow!("Could not prepare device keys."))?;
        Ok(key)
    }

    /// Browsers with the same ordinary vault can find the visit log without
    /// adding a visible Space or a new operation to an older client's sidebar.
    pub(crate) fn visit_stream(
        &self,
        root: mellow_wire::Stream,
    ) -> Result<(mellow_wire::Stream, Self)> {
        let salt = serde_json::to_vec(&root)?;
        let kdf = hkdf::Hkdf::<sha2::Sha256>::new(Some(&salt), &self.0);
        let mut ids = [0; 32];
        let mut key = Self([0; 32]);
        kdf.expand(b"Mellow Next / visit stream / 1", &mut ids)
            .map_err(|_| anyhow!("Could not prepare device keys."))?;
        kdf.expand(b"Mellow Next / visit records / 1", &mut key.0)
            .map_err(|_| anyhow!("Could not prepare device keys."))?;
        let stream = mellow_wire::Stream {
            server: root.server,
            scope: mellow_wire::Id::from_slice(&ids[..16])?,
            epoch: mellow_wire::Id::from_slice(&ids[16..])?,
        };
        Ok((stream, key))
    }

    /// A separate, randomly generated device key protects exactly one
    /// profile. The platform stores or wraps that key for the current user.
    pub fn seal_device(
        &self,
        slot: mellow_wire::Id,
        paired: bool,
        profile: &crate::Profile,
    ) -> Result<String> {
        self.seal(("device-profile", 1, slot, paired), profile)
    }

    pub fn open_device(
        &self,
        slot: mellow_wire::Id,
        paired: bool,
        sealed: &str,
    ) -> Result<crate::Profile> {
        self.open(("device-profile", 1, slot, paired), sealed)
    }

    pub(crate) fn seal(&self, context: impl Serialize, value: &impl Serialize) -> Result<String> {
        let plaintext = Zeroizing::new(serde_json::to_vec(value)?);
        Ok(URL_SAFE_NO_PAD.encode(self.seal_bytes(context, &plaintext)?))
    }

    fn seal_bytes(&self, context: impl Serialize, plaintext: &[u8]) -> Result<Vec<u8>> {
        let cipher = XChaCha20Poly1305::new((&self.0).into());
        let mut nonce = [0u8; 24];
        OsRng.fill_bytes(&mut nonce);
        let encrypted = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad: &serde_json::to_vec(&context)?,
                },
            )
            .map_err(|_| anyhow!("Could not seal record."))?;
        Ok([nonce.as_slice(), &encrypted].concat())
    }

    pub(crate) fn open<T: DeserializeOwned>(
        &self,
        context: impl Serialize,
        raw: &str,
    ) -> Result<T> {
        self.open_with(context, raw, |bytes| Ok(serde_json::from_slice(bytes)?))
    }

    pub(crate) fn open_with<T>(
        &self,
        context: impl Serialize,
        raw: &str,
        read: impl FnOnce(&[u8]) -> Result<T>,
    ) -> Result<T> {
        let bytes = URL_SAFE_NO_PAD.decode(raw)?;
        let plaintext = Zeroizing::new(self.open_bytes(context, &bytes)?);
        read(&plaintext)
    }

    fn open_bytes(&self, context: impl Serialize, bytes: &[u8]) -> Result<Vec<u8>> {
        ensure!(bytes.len() >= 40, "Truncated record.");
        let (nonce, ciphertext) = bytes.split_at(24);
        XChaCha20Poly1305::new((&self.0).into())
            .decrypt(
                XNonce::from_slice(nonce),
                Payload {
                    msg: ciphertext,
                    aad: &serde_json::to_vec(&context)?,
                },
            )
            .map_err(|_| anyhow!("Record authentication failed."))
    }
}
#[cfg(test)]
mod tests {
    use crate::{Binding, Key, Profile};
    use mellow_wire::{Id, Stream};

    #[test]
    fn device_credentials_are_bound_to_the_key_slot_and_pairing_role() {
        let slot = Id::new_v4();
        let credential = Profile {
            endpoint: "wss://sync.example/v1/live".into(),
            binding: Binding {
                device: Id::new_v4(),
                stream: Stream {
                    server: Id::new_v4(),
                    scope: Id::new_v4(),
                    epoch: Id::new_v4(),
                },
            },
            key: Key::generate().encode(),
            token: Key::generate().encode(),
        };
        let key = Key::generate();
        let sealed = key.seal_device(slot, true, &credential).unwrap();
        let opened = key.open_device(slot, true, &sealed).unwrap();
        assert_eq!(opened.binding, credential.binding);
        assert!(opened.key == credential.key && opened.token == credential.token);
        assert!(key.open_device(slot, false, &sealed).is_err());
        assert!(key.open_device(Id::new_v4(), true, &sealed).is_err());
        assert!(Key::generate().open_device(slot, true, &sealed).is_err());
        assert!(key.open_device(slot, true, &sealed[1..]).is_err());
    }
}
