//! Read the extension action for a particular Alloy browser. Never infer
//! Chrome's tab ID from a Mellow ID, a URL, or creation order.
use super::renderer::Renderer;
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

type Background = unsafe extern "C" fn() -> i32;

pub(super) struct Api {
    read: ReadStatus,
    background: Background,
    verified: OnceLock<Renderer>,
    id: String,
}

impl Api {
    pub fn load() -> Result<Self> {
        #[cfg(target_os = "linux")]
        let process = libloading::os::unix::Library::this();
        // The loader opened the framework in this app bundle privately, so a
        // global lookup can't see it. Ask for that same image again, and
        // never load another one.
        #[cfg(target_os = "macos")]
        let process = {
            use libloading::os::unix::{Library, RTLD_LAZY};
            const RTLD_NOLOAD: std::ffi::c_int = 0x10;
            let framework = std::path::Path::new(&crate::mac::bundle()?)
                .join("Contents/Frameworks/Chromium Embedded Framework.framework")
                .join("Chromium Embedded Framework")
                .canonicalize()?;
            // SAFETY: the image is already loaded. Opening it runs no code.
            unsafe { Library::open(Some(framework), RTLD_LAZY | RTLD_NOLOAD)? }
        };
        // Only query CEF's already loaded module. Never resolve a DLL from
        // the application working directory or the system search path.
        #[cfg(windows)]
        let process = libloading::os::windows::Library::open_already_loaded("libcef.dll")?;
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

    fn renderer_id(&self) -> i32 {
        // SAFETY: the library stays loaded until the process exits.
        unsafe { (self.background)() }
    }

    /// Keep a handle to the exact renderer that passed the startup check.
    /// A replacement process must pass the same check in a new helper.
    pub fn bind(&self) -> bool {
        let Some(renderer) = Renderer::open(self.renderer_id()) else {
            return false;
        };
        self.verified.set(renderer).is_ok() && self.live()
    }

    pub fn live(&self) -> bool {
        self.verified
            .get()
            .is_some_and(|renderer| renderer.live(self.renderer_id()))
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

    #[cfg(windows)]
    #[test]
    #[ignore = "Requires the stock Windows CEF runtime"]
    fn refuse_stock_cef_before_starting_a_page() {
        let _ = cef::api_hash(cef::sys::CEF_API_VERSION_LAST, 0);
        let _runtime = libloading::os::windows::Library::open_already_loaded("libcef.dll").unwrap();
        assert!(Api::load().is_err());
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
