//! A single observation for the first local test page in a fresh profile.
//! Never inspect a process on receipt of an unsolicited helper message.
use super::{Control, Process};
use mellow_sites::Engine;
use mellow_surface::ViewId;
use std::{
    num::NonZeroU32,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(test, target_os = "macos"))]
mod macos;
#[cfg(windows)]
mod windows;

/// OS observations from the scrolling fixture, without identifiers or paths.
/// No individual flag proves that an engine's sandbox is working.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RendererStatus {
    Unsupported,
    Unavailable,
    #[cfg(target_os = "linux")]
    Linux {
        count: u16,
        no_new_privs: bool,
        empty_caps: bool,
        seccomp: bool,
        added_filter: Option<bool>,
    },
    #[cfg(target_os = "macos")]
    Mac {
        page_sandboxed: bool,
        helper_sandboxed: bool,
    },
    #[cfg(windows)]
    Windows {
        integrity: u32,
        restricted: bool,
        container: bool,
    },
}

impl RendererStatus {
    /// A narrow release criterion, not a complete sandbox verdict.
    pub fn has_baseline_restrictions(self) -> bool {
        match self {
            #[cfg(target_os = "linux")]
            Self::Linux {
                count,
                no_new_privs,
                empty_caps,
                seccomp,
                added_filter,
            } => count > 0 && no_new_privs && empty_caps && seccomp && added_filter == Some(true),
            #[cfg(target_os = "macos")]
            Self::Mac {
                page_sandboxed,
                helper_sandboxed,
            } => page_sandboxed && !helper_sandboxed,
            #[cfg(windows)]
            Self::Windows {
                integrity,
                restricted,
                container,
            } => {
                // A low (0x1000) or untrusted token with additional restrictions.
                integrity <= 0x1000 && (restricted || container)
            }
            Self::Unsupported | Self::Unavailable => false,
        }
    }
}

pub(super) struct Check {
    engine: Engine,
    requested: AtomicBool,
    pid: OnceLock<NonZeroU32>,
    result: OnceLock<RendererStatus>,
}

impl Check {
    pub(super) fn for_page(engine: Engine, id: ViewId, url: &str) -> Option<Self> {
        if id != ViewId::MIN
            || !cfg!(any(windows, target_os = "linux", target_os = "macos"))
            || cfg!(target_os = "macos") && !matches!(engine, Engine::Chromium | Engine::Gecko)
            || !matches!(
                engine,
                Engine::Chromium | Engine::ChromiumUblock | Engine::Gecko | Engine::WebKit
            )
            || !url.ends_with("/wheel")
            || mellow_surface::validate(url).is_err()
        {
            return None;
        }
        let code = url.split_once("/case/")?.1.strip_suffix("/wheel")?;
        if mellow_model::Id::parse_str(code).ok()?.to_string() != code {
            return None;
        }
        Some(Self {
            engine,
            requested: AtomicBool::new(false),
            pid: OnceLock::new(),
            result: OnceLock::new(),
        })
    }

    pub(super) fn poll(&self, id: ViewId, send: impl FnOnce(Control)) -> Option<RendererStatus> {
        if id != ViewId::MIN {
            return Some(RendererStatus::Unsupported);
        }
        if !self.requested.swap(true, Ordering::AcqRel) && self.engine != Engine::WebKit {
            send(Control::Pulse {
                id,
                document: true,
                renderer: true,
            });
        }
        self.result.get().copied()
    }

    pub(super) fn received(&self, id: ViewId, pid: NonZeroU32) {
        if id == ViewId::MIN
            && self.engine != Engine::WebKit
            && self.requested.load(Ordering::Acquire)
        {
            let _ = self.pid.set(pid);
        }
    }

    // Only the supervisor can inspect its own live process tree. This code
    // runs off the UI and never blocks the event or frame readers.
    pub(super) fn sample(&self, child: &Process) {
        if !self.requested.load(Ordering::Acquire) || self.result.get().is_some() {
            return;
        }
        let target = self.pid.get().copied();
        if self.engine != Engine::WebKit && target.is_none() {
            return;
        }
        let _ = self
            .result
            .set(observe(child, self.engine, target).unwrap_or(RendererStatus::Unavailable));
    }
}

fn observe(child: &Process, engine: Engine, target: Option<NonZeroU32>) -> Option<RendererStatus> {
    #[cfg(target_os = "linux")]
    {
        linux::observe(child.child.id(), engine, target.map(NonZeroU32::get))
    }
    #[cfg(target_os = "macos")]
    {
        macos::observe(child.child.id(), engine, target?.get())
    }
    #[cfg(windows)]
    {
        let _ = engine;
        windows::observe(child, target?.get())
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = (child, engine, target);
        None
    }
}

#[cfg(all(test, any(windows, target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    const WHEEL: &str = "http://127.0.0.1:32112/case/c9f9705c-3846-4421-afc9-ec33c1db7fc9/wheel";

    #[test]
    fn absence_of_evidence_is_never_a_pass() {
        assert!(!RendererStatus::Unsupported.has_baseline_restrictions());
        assert!(!RendererStatus::Unavailable.has_baseline_restrictions());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_sandbox_inherited_from_the_helper_is_inconclusive() {
        let checked = |page_sandboxed, helper_sandboxed| {
            RendererStatus::Mac {
                page_sandboxed,
                helper_sandboxed,
            }
            .has_baseline_restrictions()
        };
        assert!(checked(true, false));
        assert!(!checked(true, true));
        assert!(!checked(false, true));
        assert!(!checked(false, false));
    }

    #[cfg(windows)]
    #[test]
    fn token_integrity_alone_cannot_meet_the_release_check() {
        let checked = |integrity, restricted, container| {
            RendererStatus::Windows {
                integrity,
                restricted,
                container,
            }
            .has_baseline_restrictions()
        };
        assert!(!checked(0, false, false));
        assert!(!checked(0x2000, true, true));
        assert!(checked(0, true, false));
        assert!(checked(0x1000, false, true));
    }

    #[test]
    fn only_a_first_loopback_wheel_check_can_request_an_identity() {
        let first = ViewId::MIN;
        let next = NonZeroU32::new(2).unwrap();
        for other in [
            WHEEL.replace("127.0.0.1", "example.org"),
            WHEEL.replace("/wheel", "/editor"),
            WHEEL.replace("c9f9705c", ".."),
            WHEEL.replace("/case/", "/case/extra/"),
        ] {
            assert!(Check::for_page(Engine::Chromium, first, &other).is_none());
        }
        assert!(Check::for_page(Engine::Gecko, next, WHEEL).is_none());
        let check = Check::for_page(Engine::Gecko, first, WHEEL).unwrap();
        check.received(first, first);
        assert!(check.pid.get().is_none());
        let mut asked = false;
        assert_eq!(
            check.poll(next, |_| panic!()),
            Some(RendererStatus::Unsupported)
        );
        assert_eq!(
            check.poll(first, |cmd| {
                assert!(matches!(
                    cmd,
                    Control::Pulse {
                        document: true,
                        renderer: true,
                        ..
                    }
                ));
                asked = true;
            }),
            None
        );
        assert!(asked);
        check.received(next, first);
        assert!(check.pid.get().is_none());
        check.received(first, next);
        check.received(first, first);
        assert_eq!(check.pid.get(), Some(&next));
        assert_eq!(check.poll(first, |_| panic!()), None);
    }
}
