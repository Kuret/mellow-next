//! Read the extension action for a particular Alloy browser. Never infer
//! Chrome's tab ID from a Mellow ID, a URL, or creation order.
use super::*;
use sha2::{Digest, Sha256};

#[repr(C)]
#[derive(Default)]
struct Raw {
    tab_id: i32,
    enabled: i32,
    extension: [u8; 32],
    badge: [u8; 12],
}

type ReadStatus = unsafe extern "C" fn(i32, *mut Raw, usize) -> i32;

pub(super) struct Api {
    read: ReadStatus,
    id: String,
}

impl Api {
    pub fn load(path: &str) -> Result<Self> {
        let process = libloading::os::unix::Library::this();
        // SAFETY: libcef is already linked for the lifetime of the process.
        // Our pinned build exports this symbol with the signature above.
        let read = unsafe { *process.get::<ReadStatus>(b"cef_mellow_blocker_status_v1\0")? };
        // Manifest without a key: Chromium uses the first 128 bits of
        // SHA-256 over the absolute path and maps each nibble to a..p.
        let id = Sha256::digest(path)[..16]
            .iter()
            .flat_map(|&byte| {
                [
                    char::from(b'a' + (byte >> 4)),
                    char::from(b'a' + (byte & 15)),
                ]
            })
            .collect();
        Ok(Self { read, id })
    }

    pub fn status(&self, browser: &Browser) -> Option<Status> {
        let mut raw = Raw::default();
        // SAFETY: caller is on the CEF UI thread. The function checks
        // the struct size and writes only to this stack frame.
        let ok = unsafe { (self.read)(browser.identifier(), &mut raw, size_of::<Raw>()) };
        if ok != 1 || raw.tab_id <= 0 || raw.extension != self.id.as_bytes() {
            return None;
        }
        let text = raw.badge.split(|c| *c == 0).next()?;
        let badge = if text
            .iter()
            .all(|c| c.is_ascii_digit() || b" kKM.>+,".contains(c))
        {
            String::from_utf8_lossy(text).into_owned()
        } else {
            String::new()
        };
        Some(Status {
            tab_id: raw.tab_id,
            enabled: raw.enabled != 0,
            badge,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::worker) struct Status {
    pub tab_id: i32,
    pub enabled: bool,
    pub badge: String,
}
