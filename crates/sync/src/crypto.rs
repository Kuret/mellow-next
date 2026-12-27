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

    pub(crate) fn seal(&self, context: impl Serialize, value: &impl Serialize) -> Result<String> {
        let cipher = XChaCha20Poly1305::new((&self.0).into());
        let mut nonce = [0u8; 24];
        OsRng.fill_bytes(&mut nonce);
        let plaintext = Zeroizing::new(serde_json::to_vec(value)?);
        let encrypted = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &plaintext,
                    aad: &serde_json::to_vec(&context)?,
                },
            )
            .map_err(|_| anyhow!("Could not seal record."))?;
        Ok(URL_SAFE_NO_PAD.encode([nonce.as_slice(), &encrypted].concat()))
    }

    pub(crate) fn open<T: DeserializeOwned>(
        &self,
        context: impl Serialize,
        raw: &str,
    ) -> Result<T> {
        let bytes = URL_SAFE_NO_PAD.decode(raw)?;
        ensure!(bytes.len() >= 40, "Truncated record.");
        let (nonce, ciphertext) = bytes.split_at(24);
        let plaintext = Zeroizing::new(
            XChaCha20Poly1305::new((&self.0).into())
                .decrypt(
                    XNonce::from_slice(nonce),
                    Payload {
                        msg: ciphertext,
                        aad: &serde_json::to_vec(&context)?,
                    },
                )
                .map_err(|_| anyhow!("Record authentication failed."))?,
        );
        Ok(serde_json::from_slice(&plaintext)?)
    }
}
