//! Read-only projection of an explicitly selected Zen session snapshot.
//! No filesystem discovery, browser integration, session keys or network.
mod project;
mod raw;
mod tree;

pub use project::{OpenTabs, PinChoice, Plan, Selection, Summary, isolated, prepare};
use uuid::Uuid;
use zeroize::Zeroizing;

// Object identity follows the stable source record, never its title, URL,
// index or snapshot timestamp. A different vault gets unrelated IDs.
fn id(scope: Uuid, kind: &str, key: &str) -> Uuid {
    Uuid::new_v5(&scope, format!("mellow/zen/1/{kind}/{key}").as_bytes())
}

pub const MAX_FILE_BYTES: usize = 32 * 1024 * 1024;
const MAX_DECODED: usize = 64 * 1024 * 1024;
const MOZ_LZ4: &[u8] = b"mozLz40\0";

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("Choose a Zen session snapshot up to 32 MB.")]
    Size,
    #[error("The compressed Zen snapshot is damaged or too large.")]
    Compression,
    #[error("Choose a copy of zen-sessions.jsonlz4 or a Zen session backup.")]
    Format,
    #[error("Select this file together with zen-sessions.jsonlz4.")]
    MissingSidebar,
    #[error("Choose one Zen snapshot and one session file from the same profile.")]
    Mismatch,
    #[error("The two files together exceed 64 MB when expanded.")]
    CombinedSize,
    #[error("There are too many items in this snapshot.")]
    Limit,
}

/// One selected sidebar or a sidebar and open tabs in either picker order.
/// Keep both inputs covered even if the first one cannot be read.
pub struct Files {
    first: Zeroizing<Vec<u8>>,
    second: Option<Zeroizing<Vec<u8>>>,
}

impl From<Vec<u8>> for Files {
    fn from(bytes: Vec<u8>) -> Self {
        Self {
            first: Zeroizing::new(bytes),
            second: None,
        }
    }
}

impl Files {
    pub fn pair(first: Vec<u8>, second: Vec<u8>) -> Self {
        Self {
            first: Zeroizing::new(first),
            second: Some(Zeroizing::new(second)),
        }
    }

    fn unpack(self) -> Result<Self, Error> {
        let first = expand(self.first, MAX_DECODED)?;
        let second = self
            .second
            .map(|buffer| expand(buffer, MAX_DECODED - first.len()))
            .transpose()?;
        Ok(Self { first, second })
    }
}

fn expand(input: Zeroizing<Vec<u8>>, budget: usize) -> Result<Zeroizing<Vec<u8>>, Error> {
    if input.is_empty() || input.len() > MAX_FILE_BYTES {
        return Err(Error::Size);
    }
    let Some(compressed) = input.strip_prefix(MOZ_LZ4) else {
        return if input.len() <= budget {
            Ok(input)
        } else {
            Err(Error::CombinedSize)
        };
    };
    let (size, block) = compressed.split_at_checked(4).ok_or(Error::Compression)?;
    let len = u32::from_le_bytes(size.try_into().unwrap()) as usize;
    if !(1..=MAX_DECODED).contains(&len) || block.is_empty() {
        return Err(Error::Compression);
    }
    if len > budget {
        return Err(Error::CombinedSize);
    }
    let mut buffer = Zeroizing::new(vec![0; len]);
    let written =
        lz4_flex::block::decompress_into(block, &mut buffer).map_err(|_| Error::Compression)?;
    if written != len {
        return Err(Error::Compression);
    }
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_mozilla_header_and_length_are_required() {
        let decode = |bytes| expand(Zeroizing::new(bytes), MAX_DECODED);
        let data = br#"{"tabs":[],"spaces":[]}"#;
        let mut file = MOZ_LZ4.to_vec();
        file.extend(lz4_flex::block::compress_prepend_size(data));
        assert_eq!(decode(file.clone()).unwrap().as_slice(), data);
        assert_eq!(decode(data.to_vec()).unwrap().as_slice(), data);
        for size in [0, data.len() as u32 + 1, data.len() as u32 - 1, u32::MAX] {
            file[8..12].copy_from_slice(&size.to_le_bytes());
            assert_eq!(decode(file.clone()), Err(Error::Compression));
        }
        for truncated in 8..=12 {
            assert_eq!(decode(file[..truncated].to_vec()), Err(Error::Compression));
        }
    }
}
