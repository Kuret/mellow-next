//! Read the extension action for a particular Alloy browser. Never infer
//! Chrome's tab ID from a Mellow ID, a URL, or creation order.
use super::*;
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fd::OwnedFd,
    process::{Pid, PidfdFlags, pidfd_open},
};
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

type Background = unsafe extern "C" fn() -> i32;

pub(super) struct Api {
    read: ReadStatus,
    background: Background,
    verified: OnceLock<OwnedFd>,
    id: String,
}

impl Api {
    pub fn load() -> Result<Self> {
        let process = libloading::os::unix::Library::this();
        // SAFETY: libcef is already linked for the lifetime of the process.
        // Our pinned build exports this symbol with the signature above.
        let read = unsafe { *process.get::<ReadStatus>(b"cef_mellow_blocker_status_v2\0")? };
        // The verified unpacked copy has its own stable ID even after an
        // upgrade to a new directory. Match Chromium's GenerateId encoding.
        let id = Sha256::digest(b"app.mellownext.experimental.chromium/ublock-origin")[..16]
            .iter()
            .flat_map(|&byte| {
                [
                    char::from(b'a' + (byte >> 4)),
                    char::from(b'a' + (byte & 15)),
                ]
            })
            .collect();
        // SAFETY: this symbol exposes a read-only atomic int, not a CEF
        // object. Calls remain valid on the IO thread during shutdown.
        let background = unsafe { *process.get::<Background>(b"cef_mellow_background_v1\0")? };
        Ok(Self {
            read,
            id,
            background,
            verified: OnceLock::new(),
        })
    }

    fn renderer(&self) -> Option<Pid> {
        // SAFETY: the library stays loaded until the process exits.
        Pid::from_raw(unsafe { (self.background)() })
    }

    /// Keep a handle to the exact renderer that passed the startup check.
    /// A replacement process must pass the same check in a new helper.
    pub fn bind(&self) -> bool {
        let Some(pid) = self.renderer() else {
            return false;
        };
        let Ok(fd) = pidfd_open(pid, PidfdFlags::empty()) else {
            return false;
        };
        self.verified.set(fd).is_ok() && self.live()
    }

    pub fn live(&self) -> bool {
        let Some(fd) = self.verified.get() else {
            return false;
        };
        // The native observer catches a reload in the same process. The
        // pidfd also catches a crash before the UI thread handles it.
        if self.renderer().is_none() {
            return false;
        }
        let mut fds = [PollFd::new(fd, PollFlags::IN)];
        loop {
            match poll(&mut fds, Some(&Timespec::default())) {
                Ok(0) => return true,
                Err(rustix::io::Errno::INTR) => continue,
                _ => return false,
            }
        }
    }

    pub fn own_origin(&self, raw: &str) -> bool {
        raw.strip_prefix("chrome-extension://") == Some(self.id.as_str())
    }

    pub fn resource<'a>(&self, raw: &'a str) -> Option<&'a str> {
        raw.strip_prefix("chrome-extension://")?
            .strip_prefix(&self.id)?
            .strip_prefix('/')
    }

    pub fn url(&self, resource: &str) -> String {
        format!("chrome-extension://{}/{resource}", self.id)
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
#[cfg(test)]
mod tests {
    use super::*;
    unsafe extern "C" fn unused(_: i32, _: *mut Raw, _: usize) -> i32 {
        0
    }

    unsafe extern "C" fn unloaded() -> i32 {
        0
    }

    #[test]
    fn only_the_pinned_extensions_own_origin_has_resource_access() {
        let api = Api {
            read: unused,
            background: unloaded,
            verified: OnceLock::new(),
            id: "abcdef".into(),
        };
        assert!(!api.live());
        assert!(!api.bind());
        let origin = "chrome-extension://abcdef";
        assert!(api.own_origin(origin));
        assert_eq!(api.resource(&api.url("css/ui.css")), Some("css/ui.css"));
        for other in [
            "chrome-extension://abcdef0",
            "chrome-extension://abcdef.example",
            "chrome-extension://abcdef@ghij",
            "https://abcdef",
            "null",
        ] {
            assert!(!api.own_origin(other));
            assert!(
                api.resource(&format!("{other}/web_accessible_resources/epicker-ui.html"))
                    .is_none()
            );
        }
    }
}
