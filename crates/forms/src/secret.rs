use anyhow::{Result, ensure};
use std::io::Read;
use zeroize::Zeroizing;

pub const MAX_VALUE: usize = 4096;

/// Intentionally no Clone, Debug, Display, comparison or serde implementations.
pub struct Secret(Zeroizing<Vec<u8>>);

impl Secret {
    pub fn new(bytes: Vec<u8>) -> Result<Self> {
        Self::checked(Zeroizing::new(bytes))
    }

    fn checked(bytes: Zeroizing<Vec<u8>>) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_VALUE && std::str::from_utf8(&bytes).is_ok() && !bytes.contains(&0),
            "Invalid private value."
        );
        Ok(Self(bytes))
    }

    pub(crate) fn read(input: &mut impl Read, len: usize) -> Result<Self> {
        ensure!(len <= MAX_VALUE, "Oversized private value.");
        let mut bytes = Zeroizing::new(vec![0; len]);
        input.read_exact(&mut bytes)?;
        Self::checked(bytes)
    }

    pub fn expose(&self) -> &[u8] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_bytes_without_echoing_them() {
        for bytes in [vec![0xff], b"private\0".to_vec(), vec![b'x'; MAX_VALUE + 1]] {
            let error = Secret::new(bytes).err().unwrap();
            assert_eq!(error.to_string(), "Invalid private value.");
        }
        assert!(Secret::read(&mut &b"short"[..], 6).is_err());
        assert!(Secret::new(vec![b'x'; MAX_VALUE]).is_ok());
    }
}
